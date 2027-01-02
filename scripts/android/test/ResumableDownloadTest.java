package xyz.pocketui.app;
import java.io.*;
import java.net.*;
import java.nio.file.*;
import java.util.*;

public final class ResumableDownloadTest {
    static final byte[] DATA=new byte[200000];
    static class Response extends HttpURLConnection {
        final boolean ranges; int offset; boolean connected;
        Response(URL u,boolean ranges){super(u);this.ranges=ranges;}
        public int getResponseCode(){String range=getRequestProperty("Range");offset=ranges&&range!=null?Integer.parseInt(range.substring(6,range.length()-1)):0;connected=true;return offset>0?206:200;}
        public long getContentLengthLong(){return DATA.length-offset;}
        public String getHeaderField(String key){return key.equals("Content-Range")?"bytes "+offset+"-"+(DATA.length-1)+"/"+DATA.length:null;}
        public InputStream getInputStream(){return new ByteArrayInputStream(DATA,offset,DATA.length-offset);}
        public void connect(){} public void disconnect(){} public boolean usingProxy(){return false;}
    }
    static ResumableDownload.Hooks hooks(long cancelAfter){return new ResumableDownload.Hooks(){long bytes;public void check()throws IOException{if(bytes>=cancelAfter)throw new IOException("cancel");}public void progress(long n){bytes=n;}};}
    /** One request as the server saw it, "status range"; the reply is chosen by the address. */
    static final class Server implements ResumableDownload.Open {
        final List<String> requests=new ArrayList<>();
        final Map<String,Integer> redirects=new HashMap<>();
        final Map<String,String> next=new HashMap<>();
        String contentRange;
        Server redirect(String from,int status,String to){redirects.put(from,status);next.put(from,to);return this;}
        public HttpURLConnection open(URL url){
            String at=url.toString();
            return new Response(url,true){
                public int getResponseCode(){
                    int status=redirects.containsKey(at)?redirects.get(at):super.getResponseCode();
                    requests.add(at+" "+status+" "+getRequestProperty("Range"));
                    return status;
                }
                public String getHeaderField(String key){
                    if(key.equals("Location"))return next.get(at);
                    return key.equals("Content-Range")&&contentRange!=null?contentRange:super.getHeaderField(key);
                }
            };
        }
    }
    interface Case{void run(File file)throws Exception;}
    static int failed;
    /** Every case runs, also after one that failed: the output names all that broke. */
    static void check(String name,Case test)throws IOException{
        Path root=Files.createTempDirectory("core-download-test");File file=root.resolve("partial").toFile();
        try{test.run(file);System.out.println("PASS "+name);}
        catch(Throwable e){failed++;System.out.println("FAIL "+name+": "+e);}
        finally{Files.deleteIfExists(file.toPath());Files.delete(root);}
    }
    static void require(boolean ok,String why){if(!ok)throw new AssertionError(why);}
    static void refused(String reason,Server server,File file)throws IOException{
        try{ResumableDownload.fetch(RELEASE,file,DATA.length,server,hooks(Long.MAX_VALUE));}
        catch(IOException e){require(reason.equals(e.getMessage()),"expected "+reason+", got "+e.getMessage());return;}
        throw new AssertionError("expected "+reason+", but the download went through");
    }
    static final int HAVE=70000;
    static final String RELEASE="https://site.test/updates/core",GITHUB="https://github.test/releases/download/v1/core",HOST="https://objects.test/core?token=short-lived";

    public static void main(String[] args)throws Exception{
        new Random(42).nextBytes(DATA);
        check("cancel keeps bytes; Range resumes; ignored Range replaces; HTTP refused",file->{
            try{ResumableDownload.fetch("https://example.test/core",file,DATA.length,u->new Response(u,true),hooks(60000));throw new AssertionError("cancel ignored");}
            catch(IOException e){if(!e.getMessage().equals("cancel"))throw e;}
            long kept=file.length();if(kept<60000||kept>=DATA.length)throw new AssertionError("partial lost");
            final String[] range={null};
            ResumableDownload.fetch("https://example.test/core",file,DATA.length,u->new Response(u,true){public int getResponseCode(){range[0]=getRequestProperty("Range");return super.getResponseCode();}},hooks(Long.MAX_VALUE));
            if(!("bytes="+kept+"-").equals(range[0])||!Arrays.equals(DATA,Files.readAllBytes(file.toPath())))throw new AssertionError("resume corrupt");
            Files.write(file.toPath(),Arrays.copyOf(DATA,12345));
            ResumableDownload.fetch("https://example.test/core",file,DATA.length,u->new Response(u,false),hooks(Long.MAX_VALUE));
            if(!Arrays.equals(DATA,Files.readAllBytes(file.toPath())))throw new AssertionError("ignored range appended");
            file.delete();
            try{ResumableDownload.fetch("http://example.test/core",file,DATA.length,u->new Response(u,true),hooks(Long.MAX_VALUE));throw new AssertionError("HTTP accepted");}catch(IOException expected){}
            if(file.exists())throw new AssertionError("insecure response written");
        });
        // The website sends a device on to the release, the release to its download host.
        check("two redirects, resumed at the third stop",file->{
            Files.write(file.toPath(),Arrays.copyOf(DATA,HAVE));
            Server server=new Server().redirect(RELEASE,307,GITHUB).redirect(GITHUB,302,HOST);
            ResumableDownload.fetch(RELEASE,file,DATA.length,server,hooks(Long.MAX_VALUE));
            String range=" bytes="+HAVE+"-";
            require(server.requests.equals(Arrays.asList(RELEASE+" 307"+range,GITHUB+" 302"+range,HOST+" 206"+range)),"requests: "+server.requests);
            require(Arrays.equals(DATA,Files.readAllBytes(file.toPath())),"wrong bytes");
        });
        check("a part of another range is refused and the kept bytes stay",file->{
            byte[] part=Arrays.copyOf(DATA,HAVE);
            Files.write(file.toPath(),part);
            Server server=new Server();
            // The length fits, the place does not.
            server.contentRange="bytes 0-"+(DATA.length-HAVE-1)+"/"+DATA.length;
            refused("Invalid download range",server,file);
            require(server.requests.size()==1,"requests: "+server.requests);
            require(Arrays.equals(part,Files.readAllBytes(file.toPath())),"the part was changed");
        });
        check("a second redirect to http is refused before it is asked",file->{
            Server server=new Server().redirect(RELEASE,307,GITHUB).redirect(GITHUB,302,HOST.replace("https:","http:"));
            refused("HTTPS required",server,file);
            require(server.requests.equals(Arrays.asList(RELEASE+" 307 null",GITHUB+" 302 null")),"requests: "+server.requests);
            require(!file.exists(),"insecure response written");
        });
        if(failed>0){System.out.println(failed+" failed");System.exit(1);}
    }
}
