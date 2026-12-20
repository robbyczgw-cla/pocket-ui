package xyz.pocketui.app;

import android.net.Uri;
import java.io.File;
import java.io.IOException;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.List;

/** A disc sheet that names files in a folder beside its own: the private copy holds them all under one folder, the start
 *  file sits where the sheet's names lead, and no name leaves the copy's folder. */
public final class GameCopySetTest {
    static void require(boolean value,String message){if(!value)throw new AssertionError(message);}
    static Uri uri(File f){return Uri.parse("file:"+f.getAbsolutePath());}
    static void put(File f,String text)throws IOException{f.getParentFile().mkdirs();Files.write(f.toPath(),text.getBytes("UTF-8"));}
    static void remove(File f){File[] in=f.listFiles();if(in!=null)for(File x:in)remove(x);f.delete();}
    public static void main(String[] args)throws Exception{
        File work=Files.createTempDirectory("game-copy-set").toFile();
        JavaReaderRule.ContextFixture c=new JavaReaderRule.ContextFixture(new File(work,"fixture"));
        GameCopy.Words words=new GameCopy.Words(){public String tooBig(String a,String b){return "too big";}public String noRoom(String a,String b){return "no room";}public String full(){return "full";}public String outside(){return "outside";}};
        GameCopy.Progress progress=new GameCopy.Progress(){final Object lock=new Object();public boolean at(long a,long b,boolean big){return true;}public boolean current(){return true;}public Object lock(){return lock;}};
        File sheet=new File(work,"src/Set/Game.cue"),track=new File(work,"src/Tracks/01.bin");
        put(sheet,"FILE \"../Tracks/01.bin\" BINARY\n");put(track,"track bytes");
        List<GameCopy.Part> parts=Arrays.asList(new GameCopy.Part(uri(sheet),"Set/Game.cue"),new GameCopy.Part(uri(track),"Tracks/01.bin"));
        File rom=new GameCopy(c).prepareSet(uri(sheet),"Game.cue",parts,"0123456789abcdef",1,"pcsx_rearmed",words,progress);
        File folder=new File(c.getFilesDir(),"content/0123456789abcdef");
        require(rom.equals(new File(folder,"Set/Game.cue")),"the start is the sheet in its folder: "+rom);
        require(new String(Files.readAllBytes(rom.toPath()),"UTF-8").contains("../Tracks/01.bin"),"sheet bytes changed");
        File found=new File(rom.getParentFile(),"../Tracks/01.bin").getCanonicalFile();
        require(found.equals(new File(folder,"Tracks/01.bin").getCanonicalFile())&&found.isFile(),"the core finds the track by the sheet's name");
        require(new String(Files.readAllBytes(found.toPath()),"UTF-8").equals("track bytes"),"track bytes changed");
        require(!new File(folder,"Game.cue").exists(),"no second copy of the sheet at the top");
        // A plain set keeps the sheet's own name; a name that leaves the copy's folder is still refused.
        require(GameCopy.startName(uri(sheet),"Game.cue",Arrays.asList(new GameCopy.Part(uri(track),"01.bin"))).equals("Game.cue"),"plain set moved its start");
        require(GameCopy.startName(uri(track),"Game.cue",parts).equals("Game.cue"),"another document's place was taken for the sheet");
        boolean refused=false;
        try{new GameCopy(c).prepareSet(uri(sheet),"Game.cue",Arrays.asList(new GameCopy.Part(uri(track),"../01.bin")),"fedcba9876543210",1,"pcsx_rearmed",words,progress);}
        catch(IOException e){refused="outside".equals(e.getMessage());}
        require(refused,"a name leaving the copy's folder was followed");
        // Sega CD cue+bin multi-file staging via PicoDrive keeps both sheet and sibling tracks together.
        File scdCue=new File(work,"src/SegaCD/Sonic.cue"),scdBin=new File(work,"src/SegaCD/Sonic (Track 01).bin");
        put(scdCue,"FILE \"Sonic (Track 01).bin\" BINARY\n");put(scdBin,"segacd track");
        List<GameCopy.Part> scdParts=Arrays.asList(new GameCopy.Part(uri(scdBin),"Sonic (Track 01).bin"));
        File scdRom=new GameCopy(c).prepareSet(uri(scdCue),"Sonic.cue",scdParts,"1122334455667788",1,"picodrive",words,progress);
        require(scdRom.equals(new File(c.getFilesDir(),"content/1122334455667788/Sonic.cue")),"Sega CD cue staged cleanly: "+scdRom);
        require(new File(scdRom.getParentFile(),"Sonic (Track 01).bin").isFile(),"Sega CD sibling track staged beside cue");
        remove(work);
        System.out.println("PASS: a sheet naming a folder beside its own is copied under the folder that holds both and starts from there");
    }
}
