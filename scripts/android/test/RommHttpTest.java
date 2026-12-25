package xyz.pocketui.app;

import com.sun.net.httpserver.HttpsConfigurator;
import com.sun.net.httpserver.HttpsServer;
import java.io.*;
import java.net.*;
import java.nio.file.*;
import java.security.KeyStore;
import java.security.cert.CertPathValidatorException;
import java.security.cert.CertificateExpiredException;
import javax.net.ssl.*;

/**
 * What RommHttp says when no answer came (`romm_net::bridge_reason` reads it). Runs on the JVM:
 * javac -d out android/java/xyz/pocketui/app/RommHttp.java scripts/android/test/RommHttpTest.java
 * && java -cp out xyz.pocketui.app.RommHttpTest
 */
public final class RommHttpTest {
    static void same(String want, String got) { if (!want.equals(got)) throw new AssertionError("want " + want + ", got " + got); }

    static Exception handshake(Exception cause) {
        SSLHandshakeException e = new SSLHandshakeException("handshake");
        e.initCause(cause);
        return e;
    }

    /** A key and certificate of its own for 127.0.0.1, made by the JDK's keytool. */
    static KeyStore identity(Path dir, String name) throws Exception {
        Path file = dir.resolve(name + ".p12");
        Process p = new ProcessBuilder(Paths.get(System.getProperty("java.home"), "bin", "keytool").toString(), "-genkeypair", "-alias", "a",
            "-keyalg", "EC", "-dname", "CN=" + name, "-ext", "san=ip:127.0.0.1", "-validity", "2", "-storetype", "PKCS12", "-storepass", "secret",
            "-keystore", file.toString()).redirectErrorStream(true).redirectOutput(ProcessBuilder.Redirect.DISCARD).start();
        if (p.waitFor() != 0) throw new AssertionError("keytool");
        KeyStore keys = KeyStore.getInstance("PKCS12");
        try (InputStream in = Files.newInputStream(file)) { keys.load(in, "secret".toCharArray()); }
        return keys;
    }

    /** Answers a request with a redirect to the address in its query, and with a file without one. */
    static HttpsServer server(KeyStore identity) throws Exception {
        KeyManagerFactory keys = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm());
        keys.init(identity, "secret".toCharArray());
        SSLContext tls = SSLContext.getInstance("TLS");
        tls.init(keys.getKeyManagers(), null, null);
        HttpsServer s = HttpsServer.create(new InetSocketAddress("127.0.0.1", 0), 0);
        s.setHttpsConfigurator(new HttpsConfigurator(tls));
        s.createContext("/", x -> {
            String to = x.getRequestURI().getQuery();
            if (to != null) {
                x.getResponseHeaders().set("Location", to);
                x.sendResponseHeaders(302, -1);
            } else {
                x.sendResponseHeaders(200, 4);
                x.getResponseBody().write("game".getBytes("UTF-8"));
            }
            x.close();
        });
        s.start();
        return s;
    }

    /** A download that ends without the file: what it says, with nothing of `part` changed. */
    static void ends(String want, String address, Path part) throws Exception {
        for (String had : new String[] {null, "ga"}) {
            Files.deleteIfExists(part);
            if (had != null) Files.write(part, had.getBytes("UTF-8"));
            same(want, RommHttp.fetch(address, "t", part.toString(), part + ".stop", "4", "test"));
            same(String.valueOf(had), Files.exists(part) ? new String(Files.readAllBytes(part), "UTF-8") : "null");
        }
    }

    /** The reason outlives a redirect and a part to go on from; everything else there is a download that broke off. */
    static void downloads() throws Exception {
        Path dir = Files.createTempDirectory("romm-http");
        SSLSocketFactory before = HttpsURLConnection.getDefaultSSLSocketFactory();
        KeyStore known = identity(dir, "known");
        HttpsServer trusted = server(known), stranger = server(identity(dir, "stranger"));
        try {
            KeyStore anchors = KeyStore.getInstance("PKCS12");
            anchors.load(null, null);
            anchors.setCertificateEntry("known", known.getCertificate("a"));
            TrustManagerFactory trust = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
            trust.init(anchors);
            SSLContext tls = SSLContext.getInstance("TLS");
            tls.init(null, trust.getTrustManagers(), null);
            HttpsURLConnection.setDefaultSSLSocketFactory(tls.getSocketFactory());

            String home = "https://127.0.0.1:" + trusted.getAddress().getPort(), other = "https://127.0.0.1:" + stranger.getAddress().getPort();
            int free;
            try (ServerSocket s = new ServerSocket(0)) { free = s.getLocalPort(); }
            Path part = dir.resolve("game.part");
            ends("ERR\nname", "https://romm.invalid/file", part);
            ends("ERR\nname", home + "/?https://romm.invalid/file", part);
            ends("ERR\ncertificate", other + "/file", part);
            ends("ERR\ncertificate", home + "/?" + other + "/file", part);
            ends("ERR\nunreachable", "https://127.0.0.1:" + free + "/file", part);
            ends("ERR\nbroke", home + "/?https://127.0.0.1:" + free + "/file", part);

            Files.deleteIfExists(part);
            same("OK", RommHttp.fetch(home + "/?" + home + "/file", "t", part.toString(), part + ".stop", "4", "test"));
            same("game", new String(Files.readAllBytes(part), "UTF-8"));
        } finally {
            HttpsURLConnection.setDefaultSSLSocketFactory(before);
            trusted.stop(0);
            stranger.stop(0);
            try (DirectoryStream<Path> files = Files.newDirectoryStream(dir)) { for (Path f : files) Files.delete(f); }
            Files.delete(dir);
        }
    }

    public static void main(String[] args) throws Exception {
        same("name", RommHttp.why(new UnknownHostException("romm.home")));
        same("certificate", RommHttp.why(handshake(new CertificateExpiredException())));
        same("certificate", RommHttp.why(handshake(new IOException(new CertPathValidatorException("no anchor")))));
        same("certificate", RommHttp.why(new SSLPeerUnverifiedException("another host")));
        same("unreachable", RommHttp.why(new SSLHandshakeException("connection closed")));
        same("unreachable", RommHttp.why(new ConnectException("refused")));
        same("unreachable", RommHttp.why(new SocketTimeoutException()));
        // RFC 6761: ".invalid" never has an address.
        same("ERR\nname", RommHttp.request("GET", "https://romm.invalid/", "", "", "test"));
        downloads();
        System.out.println("RommHttpTest ok");
    }
}
