package xyz.pocketui.app;

import java.io.*;
import java.util.Locale;

/** BIOS copies stay private. A short, unreadable or oversized replacement never damages a kept BIOS. */
final class BiosFiles {
    static int size(String name) {
        switch(name) {
            case "dc/dc_boot.bin": return 2<<20;
            case "dc/dc_flash.bin": return 128<<10;
            case "saturn_bios.bin": case "sega_101.bin": case "mpr-17933.bin": return 512<<10;
            // Sega CD / Mega-CD BIOS files (PicoDrive looks up exact case-sensitive region filenames).
            case "bios_CD_U.bin": case "bios_CD_E.bin": case "bios_CD_J.bin": return 128<<10;
            // PC Engine CD's System Cards (Beetle PCE Fast, its "CD BIOS" option; System Card 3 by default).
            case "syscard3.pce": case "syscard2.pce": case "syscard1.pce": return 256<<10;
            case "gexpress.pce": return 32<<10;
            // Famicom Disk System BIOS (Nestopia).
            case "disksys.rom": return 8<<10;
            // Console boot screen's files (`boot_screen`): the Game Boys' logos.
            case "gb_bios.bin": return 256;
            case "gbc_bios.bin": return 2304;
            case "gba_bios.bin": return 16384;
            default:
                if(name.matches("scph[0-9]{3,5}[a-z]?\\.bin")||name.equals("psxonpsp660.bin"))return 512<<10;
                return 0;
        }
    }
    private static boolean canonicalName(String name) {
        return name.equals(name.toLowerCase(Locale.ROOT))
            || name.equals("bios_CD_U.bin")
            || name.equals("bios_CD_E.bin")
            || name.equals("bios_CD_J.bin");
    }
    static void install(File folder,String name,InputStream in) throws IOException {
        int expected=size(name);
        if(expected==0||!canonicalName(name))throw new IOException("Unknown BIOS name");
        File done=new File(folder,name), parent=done.getParentFile(), part=new File(parent,done.getName()+".part");
        if(!parent.mkdirs()&&!parent.isDirectory())throw new IOException("Cannot prepare BIOS folder");
        try(FileOutputStream out=new FileOutputStream(part)) {
            if(in==null)throw new FileNotFoundException("No BIOS stream");
            byte[] bytes=new byte[65536];int n,total=0;
            while((n=in.read(bytes))!=-1){total+=n;if(total>expected)throw new IOException("BIOS is too large");out.write(bytes,0,n);}
            if(total!=expected)throw new IOException("Wrong BIOS size: "+total);
            out.getFD().sync();
        }catch(IOException|RuntimeException e){part.delete();throw e;}
        if(!part.renameTo(done)){part.delete();throw new IOException("Cannot keep BIOS copy");}
    }
    static boolean hasDreamcast(File folder) {
        File p=new File(folder,"dc/dc_boot.bin");return p.isFile()&&p.length()==size("dc/dc_boot.bin");
    }
    static boolean hasSaturn(File folder) {
        for(String name:new String[]{"saturn_bios.bin","sega_101.bin","mpr-17933.bin"}) {
            File p=new File(folder,name);if(p.isFile()&&p.length()==size(name))return true;
        }
        return false;
    }
    static boolean hasPcEngineCd(File folder) {
        for(String name:new String[]{"syscard3.pce","syscard2.pce","syscard1.pce","gexpress.pce"}) {
            File p=new File(folder,name);if(p.isFile()&&p.length()==size(name))return true;
        }
        return false;
    }
    static boolean hasFds(File folder) {
        File p=new File(folder,"disksys.rom");return p.isFile()&&p.length()==size("disksys.rom");
    }
    static boolean hasSegaCd(File folder) {
        for(String name:new String[]{"bios_CD_U.bin","bios_CD_E.bin","bios_CD_J.bin"}) {
            File p=new File(folder,name);if(p.isFile()&&p.length()==size(name))return true;
        }
        return false;
    }
}
