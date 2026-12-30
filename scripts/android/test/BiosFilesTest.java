package xyz.pocketui.app;

import java.io.*;
import java.nio.file.*;
import java.util.Arrays;

public class BiosFilesTest {
    public static void main(String[] args) throws Exception {
        File root=Files.createTempDirectory("sega-bios-").toFile();
        try {
            for(String name:new String[]{"saturn_bios.bin","sega_101.bin","mpr-17933.bin","dc/dc_boot.bin","dc/dc_flash.bin","scph5501.bin"}) {
                byte[] original=new byte[BiosFiles.size(name)];Arrays.fill(original,(byte)0x5a);
                BiosFiles.install(root,name,new ByteArrayInputStream(original));
                File target=new File(root,name);
                if(!Arrays.equals(original,Files.readAllBytes(target.toPath())))throw new AssertionError(name);
                if(args.length>0) {
                    File corpus=new File(args[0],Integer.toString(original.length));
                    for(String label:Files.readAllLines(new File(corpus,"labels").toPath())) {
                        BiosFiles.install(root,name,new ByteArrayInputStream(original));
                        File mutant=new File(corpus,label);
                        byte[] changed=mutant.isFile()?Files.readAllBytes(mutant.toPath()):null;
                        boolean exact=changed!=null&&changed.length==original.length;
                        try {
                            BiosFiles.install(root,name,changed==null?null:new ByteArrayInputStream(changed));
                            if(!exact)throw new AssertionError(name+"/"+label+": invalid size accepted");
                            if(!Arrays.equals(changed,Files.readAllBytes(target.toPath())))throw new AssertionError(name+"/"+label+": replacement differs");
                        }catch(IOException expected) {
                            if(exact)throw new AssertionError(name+"/"+label+": valid-size stream rejected",expected);
                            if(!Arrays.equals(original,Files.readAllBytes(target.toPath())))throw new AssertionError(name+"/"+label+": failed replacement damaged kept BIOS");
                        }
                        if(new File(target.getPath()+".part").exists())throw new AssertionError(name+"/"+label+": partial BIOS kept");
                    }
                    BiosFiles.install(root,name,new ByteArrayInputStream(original));
                }
                for(int len:new int[]{original.length-1,original.length+1}) {
                    try {BiosFiles.install(root,name,new ByteArrayInputStream(new byte[len]));throw new AssertionError("Bad size accepted: "+name);}
                    catch(IOException expected){}
                    if(!Arrays.equals(original,Files.readAllBytes(target.toPath())))throw new AssertionError("Kept BIOS damaged: "+name);
                    if(new File(target.getPath()+".part").exists())throw new AssertionError("Partial BIOS kept");
                }
            }
            // PC Engine CD's System Cards, FDS BIOS, Sega CD region BIOS and the Game Boys' boot files: kept at their exact size, refused at any other.
            if(BiosFiles.hasPcEngineCd(root)||BiosFiles.hasFds(root)||BiosFiles.hasSegaCd(root))throw new AssertionError("BIOS reported present before install");
            for(String name:new String[]{"syscard3.pce","syscard2.pce","syscard1.pce","gexpress.pce","disksys.rom","bios_CD_U.bin","bios_CD_E.bin","bios_CD_J.bin","gb_bios.bin","gbc_bios.bin","gba_bios.bin"}) {
                if(BiosFiles.size(name)==0)throw new AssertionError("Refused: "+name);
                byte[] original=new byte[BiosFiles.size(name)];Arrays.fill(original,(byte)0x3c);
                BiosFiles.install(root,name,new ByteArrayInputStream(original));
                if(!Arrays.equals(original,Files.readAllBytes(new File(root,name).toPath())))throw new AssertionError(name);
                try {BiosFiles.install(root,name,new ByteArrayInputStream(new byte[original.length-1]));throw new AssertionError("Bad size accepted: "+name);}
                catch(IOException expected){}
            }
            if(!BiosFiles.hasDreamcast(root))throw new AssertionError("Imported Dreamcast BIOS not usable");
            byte[] boot=Files.readAllBytes(new File(root,"dc/dc_boot.bin").toPath());
            try {
                BiosFiles.install(root,"dc/dc_boot.bin",new InputStream(){public int read()throws IOException{throw new IOException("Provider disappeared");}});
                throw new AssertionError("Lost provider accepted");
            }catch(IOException expected){}
            if(!Arrays.equals(boot,Files.readAllBytes(new File(root,"dc/dc_boot.bin").toPath())))throw new AssertionError("Lost provider damaged BIOS");
            if(!BiosFiles.hasSaturn(root))throw new AssertionError("Imported Saturn BIOS not usable");
            if(!BiosFiles.hasPcEngineCd(root))throw new AssertionError("Imported PC Engine CD BIOS not usable");
            if(!BiosFiles.hasFds(root))throw new AssertionError("Imported FDS BIOS not usable");
            if(!BiosFiles.hasSegaCd(root))throw new AssertionError("Imported Sega CD BIOS not usable");
            for(String name:new String[]{"../dc_boot.bin","dc/../saturn_bios.bin","Game.bin","dc/dc_flash.bin/extra","bios_cd_u.bin","BIOS_CD_E.BIN"}) {
                try {BiosFiles.install(root,name,new ByteArrayInputStream(new byte[0]));throw new AssertionError("Unsafe name accepted");}
                catch(IOException expected){}
            }
            // Other names of a Sega CD BIOS are mapped before the copy: the player keeps its own names only, also at the right size.
            for(String name:new String[]{"us_scd1_9210.bin","eu_mcd1_9210.bin","jp_mcd1_9112.bin","bios_cd_u.bin"}) {
                try {BiosFiles.install(root,name,new ByteArrayInputStream(new byte[128<<10]));throw new AssertionError("Kept under another name: "+name);}
                catch(IOException expected){}
                if(new File(root,name).exists())throw new AssertionError("Kept under another name: "+name);
            }
            System.out.println("BIOS: Saturn/PS1/Dreamcast/PC Engine CD/boot screen sizes, private paths and replacement preservation passed"+(args.length>0?"; 66 shared-policy file-fault probes":""));
        }finally {
            try(java.util.stream.Stream<Path> paths=Files.walk(root.toPath())) {
                paths.sorted(java.util.Comparator.reverseOrder()).forEach(p->{try{Files.delete(p);}catch(IOException e){throw new UncheckedIOException(e);}});
            }
        }
    }
}
