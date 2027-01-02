package xyz.pocketui.app;

import java.io.*;
import java.net.*;
import java.security.cert.CertPathValidatorException;
import java.security.cert.CertificateException;
import javax.net.ssl.SSLPeerUnverifiedException;

/**
 * RomM over HTTPS through Android's certificate store (the Rust side, `romm_net::AndroidNet`; plain `http://` at home goes
 * through Rust's own client, as the APK allows no clear text here). Worker threads only. HTTPS only, also across
 * redirects, and the token only ever goes to the host it was given for; it is never logged or written anywhere.
 */
final class RommHttp {
    private static final int CONNECT_MS = 8000, READ_MS = 45000;
    private static final long ANSWER_LIMIT = 96L * 1024 * 1024;

    private RommHttp() {}

    /** Why no answer came, in the words `romm_net` knows: "name", "certificate" or "unreachable". */
    static String why(Throwable e) {
        // A chain that loops ends here too.
        for (int depth = 0; e != null && depth < 16; e = e.getCause(), depth++) {
            if (e instanceof UnknownHostException) return "name";
            if (e instanceof CertificateException || e instanceof CertPathValidatorException || e instanceof SSLPeerUnverifiedException) return "certificate";
        }
        return "unreachable";
    }

    private static HttpURLConnection open(URL url, String method, String token, String userAgent, URL first) throws IOException {
        if (!"https".equals(url.getProtocol())) throw new IOException("HTTPS required");
        HttpURLConnection c = (HttpURLConnection) url.openConnection();
        c.setConnectTimeout(CONNECT_MS);
        c.setReadTimeout(READ_MS);
        c.setInstanceFollowRedirects(false);
        c.setRequestMethod(method);
        c.setRequestProperty("User-Agent", userAgent);
        c.setRequestProperty("Accept", "application/json");
        c.setRequestProperty("Accept-Encoding", "identity");
        int port = url.getPort() == -1 ? url.getDefaultPort() : url.getPort(), was = first.getPort() == -1 ? first.getDefaultPort() : first.getPort();
        boolean sameHost = url.getHost().equalsIgnoreCase(first.getHost()) && port == was && url.getProtocol().equals(first.getProtocol());
        if (!token.isEmpty() && sameHost) c.setRequestProperty("Authorization", "Bearer " + token);
        return c;
    }

    /** One request: "OK\n<status>\n<body>" when the server answered (any status), else "ERR\n<why>". */
    static String request(String method, String address, String token, String json, String userAgent) {
        try {
            URL first = new URL(address), url = first;
            boolean resend = false;
            for (int hop = 0; hop < 4; hop++) {
                // A 307/308 keeps the method and body (a label's PUT stays a PUT); other redirects go on as a GET.
                boolean keep = hop == 0 || resend;
                HttpURLConnection c = open(url, keep ? method : "GET", token, userAgent, first);
                try {
                    if (keep && !json.isEmpty()) {
                        c.setDoOutput(true);
                        c.setRequestProperty("Content-Type", "application/json");
                        byte[] body = json.getBytes("UTF-8");
                        c.setFixedLengthStreamingMode(body.length);
                        try (OutputStream out = c.getOutputStream()) { out.write(body); }
                    }
                    int status = c.getResponseCode();
                    if (status >= 300 && status < 400 && c.getHeaderField("Location") != null) {
                        url = new URL(url, c.getHeaderField("Location"));
                        // Only a 307/308 to the request as sent keeps its method (after a 303's GET it stays a GET).
                        resend = keep && (status == 307 || status == 308);
                        continue;
                    }
                    InputStream in = status >= 400 ? c.getErrorStream() : c.getInputStream();
                    ByteArrayOutputStream text = new ByteArrayOutputStream();
                    if (in != null) {
                        try (InputStream stream = in) {
                            byte[] buffer = new byte[16384];
                            int n;
                            while ((n = stream.read(buffer)) != -1) {
                                if (text.size() + n > ANSWER_LIMIT) return "ERR\nanswer too large";
                                text.write(buffer, 0, n);
                            }
                        }
                    }
                    return "OK\n" + status + "\n" + text.toString("UTF-8");
                } finally { c.disconnect(); }
            }
            return "ERR\ntoo many redirects";
        } catch (IOException | RuntimeException e) {
            return "ERR\n" + why(e);
        }
    }

    /**
     * Appends the file at `address` to `destination` from its current length (a range request). "OK" when it is whole,
     * "HTTP <status>" for an answer that isn't the file, else "ERR\n" and {@link #why}, stopped, nospace, write or broke.
     * Stops when `stopFile` appears (B on the Pocket); a transfer that moves under 1 KB in 45 s is given up.
     */
    static String fetch(String address, String token, String destination, String stopFile, String size, String userAgent) {
        File file = new File(destination), stop = new File(stopFile);
        long expected;
        try { expected = Long.parseLong(size); } catch (NumberFormatException e) { expected = 0; }
        long offset = file.length();
        boolean anything = false;
        try {
            URL first = new URL(address), url = first;
            for (int hop = 0; hop < 4; hop++) {
                HttpURLConnection c = open(url, "GET", token, userAgent, first);
                if (offset > 0) c.setRequestProperty("Range", "bytes=" + offset + "-");
                try {
                    int status = c.getResponseCode();
                    anything = true;
                    if (status >= 300 && status < 400 && c.getHeaderField("Location") != null) {
                        url = new URL(url, c.getHeaderField("Location"));
                        continue;
                    }
                    boolean append = status == 206 && offset > 0;
                    if (status != 200 && !append) return "HTTP " + status;
                    try (InputStream in = c.getInputStream(); FileOutputStream out = new FileOutputStream(file, append)) {
                        byte[] buffer = new byte[65536];
                        long total = append ? offset : 0, movedAt = System.nanoTime(), movedBytes = total;
                        int n;
                        while ((n = in.read(buffer)) != -1) {
                            if (stop.exists()) return "ERR\nstopped";
                            if (expected > 0 && total + n > expected) return "ERR\nbroke";
                            try { out.write(buffer, 0, n); }
                            catch (IOException e) { return file.getUsableSpace() < 4L * 1024 * 1024 ? "ERR\nnospace" : "ERR\nwrite"; }
                            total += n;
                            if (total - movedBytes >= 1024) { movedAt = System.nanoTime(); movedBytes = total; }
                            else if (System.nanoTime() - movedAt > 45L * 1000000000) return "ERR\nbroke";
                        }
                        out.getFD().sync();
                    }
                    return "OK";
                } finally { c.disconnect(); }
            }
            return "ERR\nbroke";
        } catch (FileNotFoundException e) {
            return "ERR\nwrite";
        } catch (IOException | RuntimeException e) {
            // An unknown name or an untrusted certificate stays that, also behind a redirect.
            String why = why(e);
            boolean begun = anything || file.length() > offset;
            return begun && why.equals("unreachable") ? "ERR\nbroke" : "ERR\n" + why;
        }
    }

    private static int indexOfByte(byte[] data, int from, byte needle) {
        for (int i = from; i < data.length; i++) {
            if (data[i] == needle) return i;
        }
        return -1;
    }

    private static boolean containsBytes(byte[] haystack, byte[] needle) {
        if (needle.length == 0 || needle.length > haystack.length) return false;
        outer:
        for (int i = 0; i <= haystack.length - needle.length; i++) {
            for (int j = 0; j < needle.length; j++) {
                if (haystack[i + j] != needle[j]) continue outer;
            }
            return true;
        }
        return false;
    }

    /**
     * Sends the file at `path` as the form field `field` named `fileName` (multipart/form-data, one POST; a 307/308 is followed):
     * how RomM takes a save (`romm_saves`). "OK\n<status>\n<body>" when the server answered, else "ERR\n<why>".
     * `field` and `fileName` come without quotes or line breaks (`romm_net::form_name`).
     */
    static String upload(String address, String token, String path, String field, String fileName, String userAgent) {
        return uploadFields(address, token, "", path, field, fileName, userAgent);
    }

    /**
     * Sends UTF-8 byte-length-framed text fields (`<klen>:<vlen>\n<k><v>`) followed by the file at `path` as a single
     * multipart/form-data POST (used by RomM 5.5+ `POST /api/snapshots`).
     */
    static String uploadFields(String address, String token, String encodedFields, String path, String field, String fileName, String userAgent) {
        try {
            File file = new File(path);
            if (!file.isFile() || file.length() > 64L * 1024 * 1024) return "ERR\nfile";
            byte[] data = new byte[(int) file.length()];
            try (DataInputStream in = new DataInputStream(new FileInputStream(file))) { in.readFully(data); }
            byte[] rawFields = encodedFields != null ? encodedFields.getBytes("UTF-8") : new byte[0];
            String boundary = "pocket-ui-" + Long.toHexString(System.nanoTime()) + Long.toHexString(data.length);
            while (containsBytes(data, boundary.getBytes("UTF-8")) || containsBytes(rawFields, boundary.getBytes("UTF-8"))) {
                boundary += "x";
            }
            ByteArrayOutputStream prefix = new ByteArrayOutputStream();
            int pos = 0;
            while (pos < rawFields.length) {
                int colon = indexOfByte(rawFields, pos, (byte) ':');
                int nl = colon >= 0 ? indexOfByte(rawFields, colon + 1, (byte) '\n') : -1;
                if (colon < 0 || nl < 0) return "ERR\nfields";
                int kLen = Integer.parseInt(new String(rawFields, pos, colon - pos, "UTF-8"));
                int vLen = Integer.parseInt(new String(rawFields, colon + 1, nl - colon - 1, "UTF-8"));
                pos = nl + 1;
                if (kLen < 0 || vLen < 0 || pos + kLen + vLen > rawFields.length) return "ERR\nfields";
                String fk = new String(rawFields, pos, kLen, "UTF-8");
                pos += kLen;
                prefix.write(("--" + boundary + "\r\nContent-Disposition: form-data; name=\"" + fk + "\"\r\n\r\n").getBytes("UTF-8"));
                prefix.write(rawFields, pos, vLen);
                prefix.write("\r\n".getBytes("UTF-8"));
                pos += vLen;
            }
            prefix.write(("--" + boundary + "\r\nContent-Disposition: form-data; name=\"" + field + "\"; filename=\"" + fileName
                + "\"\r\nContent-Type: application/octet-stream\r\n\r\n").getBytes("UTF-8"));
            byte[] head = prefix.toByteArray();
            byte[] tail = ("\r\n--" + boundary + "--\r\n").getBytes("UTF-8");
            URL first = new URL(address), url = first;
            for (int hop = 0; hop < 4; hop++) {
                HttpURLConnection c = open(url, "POST", token, userAgent, first);
                try {
                    c.setDoOutput(true);
                    c.setRequestProperty("Content-Type", "multipart/form-data; boundary=" + boundary);
                    c.setFixedLengthStreamingMode(head.length + data.length + tail.length);
                    try (OutputStream out = c.getOutputStream()) { out.write(head); out.write(data); out.write(tail); }
                    int status = c.getResponseCode();
                    // A proxy's 307/308 keeps the POST: sent again there (HTTPS only, the token only to the first host: `open`).
                    if ((status == 307 || status == 308) && c.getHeaderField("Location") != null) {
                        URL next = new URL(url, c.getHeaderField("Location"));
                        // The save goes nowhere but the server it was meant for.
                        int port = next.getPort() == -1 ? next.getDefaultPort() : next.getPort(), was = first.getPort() == -1 ? first.getDefaultPort() : first.getPort();
                        if (!next.getHost().equalsIgnoreCase(first.getHost()) || port != was) return "OK\n" + status + "\n";
                        url = next;
                        continue;
                    }
                    InputStream in = status >= 400 ? c.getErrorStream() : c.getInputStream();
                    ByteArrayOutputStream text = new ByteArrayOutputStream();
                    if (in != null) {
                        try (InputStream stream = in) {
                            byte[] buffer = new byte[16384];
                            int n;
                            while ((n = stream.read(buffer)) != -1) {
                                if (text.size() + n > ANSWER_LIMIT) return "ERR\nanswer too large";
                                text.write(buffer, 0, n);
                            }
                        }
                    }
                    return "OK\n" + status + "\n" + text.toString("UTF-8");
                } finally { c.disconnect(); }
            }
            return "ERR\ntoo many redirects";
        } catch (IOException | RuntimeException e) {
            return "ERR\n" + why(e);
        }
    }
}
