package xyz.pocketui.app;

import java.io.*;
import java.nio.file.*;
import java.util.*;

/** Runs on the host JDK: no Android runtime, emulator or player's files. */
public final class SystemAssetsTest {
    static final class Assets implements SystemAssets.Source {
        final Map<String,byte[]> files=new TreeMap<>();
        boolean fail;
        Assets(){
            for(String name:new String[]{"compat.ini","ppge_atlas.zim","vfpu/table.dat","flash0/font/ltn0.pgf"})
                files.put("system/PPSSPP/"+name,("pinned "+name).getBytes(java.nio.charset.StandardCharsets.UTF_8));
        }
        public String[] list(String path){
            Set<String> children=new TreeSet<>();
            for(String name:files.keySet())if(name.startsWith(path+"/"))children.add(name.substring(path.length()+1).split("/",2)[0]);
            return children.toArray(new String[0]);
        }
        public InputStream open(String path)throws IOException{
            byte[] data=files.get(path);if(data==null)throw new FileNotFoundException(path);
            if(fail)return new InputStream(){int read;public int read()throws IOException{if(read==3)throw new IOException("interrupted");return data[read++];}};
            return new ByteArrayInputStream(data);
        }
    }
    static void require(boolean yes,String why){if(!yes)throw new AssertionError(why);}
    static byte[] read(File folder,String name)throws IOException{return Files.readAllBytes(folder.toPath().resolve(name));}
    public static void main(String[] args)throws Exception{
        Path root=Files.createTempDirectory("ppsspp-assets-");
        try{
            Assets assets=new Assets();File cache=root.resolve("cache").toFile();
            require(cache.mkdir(),"no cache folder");
            // What the core reads, with a player's font, lies elsewhere and is not this class's business.
            Path font=root.resolve("bios/PPSSPP/flash0/font/ltn0.pgf");
            Files.createDirectories(font.getParent());Files.write(font,new byte[]{42});
            Path foreign=cache.toPath().resolve("compat.ini.pocket-part");
            Files.write(foreign,new byte[]{7});
            assets.fail=true;
            try{SystemAssets.unpack(assets,"system/PPSSPP",cache);throw new AssertionError("copy should fail");}catch(IOException expected){}
            require(cache.list().length==1,"a broken copy was left behind");
            assets.fail=false;
            File one=SystemAssets.unpack(assets,"system/PPSSPP",cache),two=SystemAssets.unpack(assets,"system/PPSSPP",cache);
            require(!one.equals(two),"two starts shared one folder");
            for(File folder:new File[]{one,two})for(Map.Entry<String,byte[]> file:assets.files.entrySet())
                require(Arrays.equals(read(folder,file.getKey().substring("system/PPSSPP/".length())),file.getValue()),"not whole: "+file.getKey());
            try{SystemAssets.unpack(assets,"system/none",cache);throw new AssertionError("an APK without the files should be an error");}catch(IOException expected){}
            require(one.setLastModified(1000),"no time set");
            SystemAssets.sweep(cache,2000);
            require(!one.exists()&&two.exists(),"only what is old goes");
            // Neither a link with our prefix nor one inside an old folder of ours leads out of the cache.
            Path outside=Files.createDirectories(root.resolve("outside")),kept=Files.write(outside.resolve("save.bin"),new byte[]{9});
            require(outside.toFile().setLastModified(1000),"no time set");
            Files.createSymbolicLink(cache.toPath().resolve("system-assets-link"),outside);
            File old=SystemAssets.unpack(assets,"system/PPSSPP",cache);
            Files.createSymbolicLink(old.toPath().resolve("flash0/link"),outside);
            require(old.setLastModified(1000),"no time set");
            SystemAssets.sweep(cache,2000);
            require(!old.exists(),"an old folder with a link in it stays");
            require(Files.exists(kept)&&Arrays.equals(Files.readAllBytes(kept),new byte[]{9}),"deleted through a link");
            require(Arrays.equals(Files.readAllBytes(foreign),new byte[]{7}),"a foreign file was touched");
            require(Arrays.equals(Files.readAllBytes(font),new byte[]{42}),"the player's font was touched");
            System.out.println("system assets: interrupted copy, folders of their own, leftovers, links and foreign files ok");
        }finally{
            try(java.util.stream.Stream<Path> paths=Files.walk(root)){
                for(Path p:(Iterable<Path>)paths.sorted(Comparator.reverseOrder())::iterator)Files.delete(p);
            }
        }
    }
}
