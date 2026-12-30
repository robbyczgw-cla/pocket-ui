package xyz.pocketui.app;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;

/**
 * Unpacks an emulator's files from the APK into a new folder of their own in the app's cache. It never writes where the core
 * reads them: `src/psp_system.rs` takes them from here and decides, file by file, what is the player's and stays.
 */
final class SystemAssets {
    interface Source {
        String[] list(String path) throws IOException;
        InputStream open(String path) throws IOException;
    }
    private static final String PREFIX="system-assets-";
    private static int next;

    /** The new folder with everything below `path`, or an exception and nothing left behind. The caller removes it. */
    static synchronized File unpack(Source source, String path, File cache) throws IOException {
        File folder;
        do folder=new File(cache,PREFIX+System.nanoTime()+"-"+next++);while(folder.exists());
        if(!folder.mkdirs())throw new IOException("System folder unavailable");
        try{
            if(copy(source,path,folder)==0)throw new IOException("No files in "+path);
            return folder;
        }catch(IOException|RuntimeException error){remove(folder);throw error;}
    }
    /** Folders that a start which was killed left behind. Only our own names, right in the cache, and never through a link. */
    static synchronized void sweep(File cache,long olderThan){
        File[] all=cache.listFiles();
        if(all==null)return;
        for(File one:all)if(one.getName().startsWith(PREFIX)&&!Files.isSymbolicLink(one.toPath())&&one.isDirectory()&&one.lastModified()<olderThan)remove(one);
    }
    private static int copy(Source source,String path,File folder)throws IOException{
        int copied=0;
        for(String child:source.list(path)){
            String from=path+"/"+child;File to=new File(folder,child);
            if(source.list(from).length>0){
                if(!to.mkdir())throw new IOException("System folder unavailable");
                copied+=copy(source,from,to);
                continue;
            }
            try(InputStream input=source.open(from);FileOutputStream output=new FileOutputStream(to)){
                byte[] buffer=new byte[16384];int n;
                while((n=input.read(buffer))!=-1)output.write(buffer,0,n);
            }
            copied++;
        }
        return copied;
    }
    private static void remove(File file){
        // A link goes as itself. What it points at isn't ours.
        File[] children=Files.isSymbolicLink(file.toPath())?null:file.listFiles();
        if(children!=null)for(File child:children)remove(child);
        file.delete();
    }
}
