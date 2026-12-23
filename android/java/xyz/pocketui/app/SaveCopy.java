package xyz.pocketui.app;

import android.content.ContentResolver;
import android.content.UriPermission;
import android.database.Cursor;
import android.net.Uri;
import android.provider.DocumentsContract;
import org.json.JSONArray;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.HashMap;
import java.util.Map;

/**
 * Saves copied into the player's chosen folder (src/save_copy.rs decides; this only moves bytes). The copies sit in
 * `pocket-ui saves/<game>/…` inside one picked tree, written through the Storage Access Framework, so they stay when the
 * app is removed. Worker threads only. Every call answers "ok[\n…]", "no-access", "gone" or "error\n<why>": the Rust
 * side turns those into words for the player.
 */
final class SaveCopy {
    static final String FOLDER = "pocket-ui saves";
    private static final String TAG = "PocketMvp";
    private static final String BINARY = "application/octet-stream";
    private final ContentResolver resolver;
    private final Uri tree;
    /** Folder path ("pocket-ui saves/Zelda [..]/saves") → document id, for this run. */
    private final Map<String, String> ids = new HashMap<>();

    SaveCopy(ContentResolver resolver, String root) { this.resolver = resolver; this.tree = Uri.parse(root); }

    /** "ok" when pocket-ui may write into the tree (and it answers), "read-only", "lost" (no grant) or "gone". */
    static String state(ContentResolver resolver, String root) {
        Uri tree = Uri.parse(root);
        boolean read = false, write = false;
        for (UriPermission p : resolver.getPersistedUriPermissions()) {
            if (!p.getUri().equals(tree)) continue;
            read |= p.isReadPermission();
            write |= p.isWritePermission();
        }
        if (!read && !write) return "lost";
        try (Cursor c = resolver.query(DocumentsContract.buildChildDocumentsUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree)),
                new String[]{DocumentsContract.Document.COLUMN_DOCUMENT_ID}, null, null, null)) {
            if (c == null) return "gone";
        } catch (SecurityException e) { return "lost"; }
        catch (RuntimeException e) { return "gone"; }
        return write ? "ok" : "read-only";
    }

    private static String failure(Exception e) {
        android.util.Log.w(TAG, "save copy", e);
        if (e instanceof SecurityException) return "no-access";
        if (e instanceof FileNotFoundException || e instanceof IllegalArgumentException) return "gone";
        return "error\n" + e;
    }

    private Uri doc(String id) { return DocumentsContract.buildDocumentUriUsingTree(tree, id); }
    private Uri children(String id) { return DocumentsContract.buildChildDocumentsUriUsingTree(tree, id); }

    /** The id of `name` below `parent` and whether it is a folder; null when there is none. */
    private String[] child(String parent, String name) throws IOException {
        try (Cursor c = resolver.query(children(parent), new String[]{DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME, DocumentsContract.Document.COLUMN_MIME_TYPE}, null, null, null)) {
            if (c == null) throw new FileNotFoundException("The folder gave no list");
            while (c.moveToNext()) if (name.equals(c.getString(1))) return new String[]{c.getString(0), DocumentsContract.Document.MIME_TYPE_DIR.equals(c.getString(2)) ? "dir" : "file"};
        }
        return null;
    }

    /** The folder at `parts` below the tree (created when `create`); null when it is not there. */
    private String folder(String[] parts, boolean create) throws IOException {
        String id = DocumentsContract.getTreeDocumentId(tree), path = "";
        for (String part : parts) {
            path = path.isEmpty() ? part : path + "/" + part;
            String known = ids.get(path);
            if (known != null) { id = known; continue; }
            String[] found = child(id, part);
            if (found != null && !found[1].equals("dir")) throw new IOException(part + " is a file, not a folder");
            if (found == null) {
                if (!create) return null;
                Uri made = DocumentsContract.createDocument(resolver, doc(id), DocumentsContract.Document.MIME_TYPE_DIR, part);
                if (made == null) throw new IOException("The folder " + part + " could not be made");
                found = new String[]{DocumentsContract.getDocumentId(made), "dir"};
                if (path.equals(FOLDER)) readme(found[0]);
            }
            id = found[0];
            ids.put(path, id);
        }
        return id;
    }
    /** What the folder is, for whoever finds it. Best effort. */
    private void readme(String folder) {
        try {
            put(folder, "README.txt", ("These are copies of your pocket-ui saves and save states, one folder per game.\n"
                + "They stay when pocket-ui is removed. Install pocket-ui again and choose the folder that holds this one:\n"
                + "the saves come back by themselves. Do not rename or edit the files in here.\n").getBytes(StandardCharsets.UTF_8));
            put(folder, ".nomedia", new byte[0]); // the pictures of the save slots stay out of the gallery
        } catch (IOException | RuntimeException e) { android.util.Log.i(TAG, "save copy: no readme: " + e); }
    }

    private void put(String folderId, String name, byte[] bytes) throws IOException {
        try (OutputStream out = open(folderId, name)) { out.write(bytes); }
    }
    /**
     * A new file `name` in the folder, an old one of that name removed first: a provider whose "w" does not truncate never
     * leaves the end of a longer old file. Only for names the game's current list does not need (src/save_copy.rs writes a
     * file into the place its list does not name, and copy.json only while copy.next.json is whole).
     */
    private OutputStream fresh(String folderId, String name) throws IOException {
        String[] found = child(folderId, name);
        if (found != null) {
            if (found[1].equals("dir")) throw new IOException(name + " is a folder");
            boolean gone;
            try { gone = DocumentsContract.deleteDocument(resolver, doc(found[0])); }
            catch (SecurityException | IOException | UnsupportedOperationException | IllegalArgumentException e) { gone = false; }
            // A folder that lets pocket-ui write but not delete: written over as before ("wt" truncates where it can).
            if (!gone) android.util.Log.i(TAG, "save copy: " + name + " written over, the folder does not delete");
        }
        return open(folderId, name);
    }
    /** An output stream that replaces the file `name` in the folder, made when there is none. */
    private OutputStream open(String folderId, String name) throws IOException {
        String[] found = child(folderId, name);
        Uri file;
        if (found == null) {
            file = DocumentsContract.createDocument(resolver, doc(folderId), BINARY, name);
            if (file == null) throw new IOException(name + " could not be made");
            String[] back = child(folderId, name);
            if (back == null) { try { DocumentsContract.deleteDocument(resolver, file); } catch (Exception ignored) {} throw new IOException("The folder renamed " + name); }
        } else if (found[1].equals("dir")) throw new IOException(name + " is a folder");
        else file = doc(found[0]);
        OutputStream out;
        try { out = resolver.openOutputStream(file, "wt"); } catch (Exception e) { out = resolver.openOutputStream(file, "w"); }
        if (out == null) throw new IOException("The folder gave no file to write");
        return out;
    }

    /** The names of the folders in `pocket-ui saves`; "ok\n[…]". Starts a run: forgets what was looked up. */
    String games() {
        ids.clear();
        try {
            String root = folder(new String[]{FOLDER}, false);
            JSONArray names = new JSONArray();
            if (root != null) try (Cursor c = resolver.query(children(root), new String[]{DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                    DocumentsContract.Document.COLUMN_MIME_TYPE}, null, null, null)) {
                if (c != null) while (c.moveToNext()) if (DocumentsContract.Document.MIME_TYPE_DIR.equals(c.getString(1))) names.put(c.getString(0));
            }
            return "ok\n" + names;
        } catch (Exception e) { return failure(e); }
    }

    /** The game's two lists (src/save_copy.rs: copy.next.json is written first, copy.json after it). */
    private static String listName(String name) throws IOException {
        if (!name.equals("copy.json") && !name.equals("copy.next.json")) throw new IOException("Not a list: " + name);
        return name;
    }

    /** "ok\n<text>" or "ok" with nothing after it when the game has no list `name`. */
    String manifest(String dir, String name) {
        try {
            String folder = folder(new String[]{FOLDER, dir}, false);
            String[] found = folder == null ? null : child(folder, listName(name));
            if (found == null) return "ok";
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            // Listed but not readable is an error of that list ("error"), not a folder that is gone: the other list is
            // read instead (src/save_copy.rs read_list).
            InputStream opened;
            try { opened = resolver.openInputStream(doc(found[0])); } catch (FileNotFoundException e) { throw new IOException(name + " can't be opened: " + e.getMessage()); }
            try (InputStream in = opened) {
                if (in == null) throw new IOException(name + " can't be opened");
                byte[] block = new byte[1 << 14];
                for (int n; (n = in.read(block)) > 0; ) {
                    if (out.size() + n > (8 << 20)) throw new IOException("The list is too long");
                    out.write(block, 0, n);
                }
            }
            return "ok\n" + new String(out.toByteArray(), StandardCharsets.UTF_8);
        } catch (Exception e) { return failure(e); }
    }

    /** Copies the local file into `pocket-ui saves/<dir>/<rel>`. */
    String put(String dir, String rel, String local) {
        try {
            String[] parts = rel.split("/");
            String[] path = new String[2 + parts.length - 1];
            path[0] = FOLDER; path[1] = dir;
            System.arraycopy(parts, 0, path, 2, parts.length - 1);
            String folder = folder(path, true);
            byte[] block = new byte[1 << 16];
            try (InputStream in = new FileInputStream(local); OutputStream out = fresh(folder, parts[parts.length - 1])) {
                for (int n; (n = in.read(block)) > 0; ) out.write(block, 0, n);
            }
            return "ok";
        } catch (Exception e) { return failure(e); }
    }

    String putManifest(String dir, String name, String text) {
        try {
            String folder = folder(new String[]{FOLDER, dir}, true);
            // Made new each time; the other list is whole meanwhile (src/save_copy.rs: copy.next.json is written while
            // copy.json is whole, copy.json while copy.next.json is).
            try (OutputStream out = fresh(folder, listName(name))) { out.write(text.getBytes(StandardCharsets.UTF_8)); }
            return "ok";
        } catch (Exception e) { return failure(e); }
    }

    /** Removes `pocket-ui saves/<dir>/<rel>` (a file, or a folder with what is in it); "ok" also when it is not there. */
    String remove(String dir, String rel) {
        try {
            String[] parts = rel.split("/");
            for (String part : parts) if (part.isEmpty() || part.equals(".") || part.equals("..")) throw new IOException("Not a name in the copy: " + rel);
            String[] path = new String[2 + parts.length - 1];
            path[0] = FOLDER; path[1] = dir;
            System.arraycopy(parts, 0, path, 2, parts.length - 1);
            String folder = folder(path, false);
            String[] found = folder == null ? null : child(folder, parts[parts.length - 1]);
            if (found == null) return "ok";
            if (!DocumentsContract.deleteDocument(resolver, doc(found[0]))) throw new IOException(rel + " could not be removed");
            String gone = FOLDER + "/" + dir + "/" + rel;
            ids.keySet().removeIf(known -> known.equals(gone) || known.startsWith(gone + "/"));
            return "ok";
        } catch (Exception e) { return failure(e); }
    }

    /** Copies `pocket-ui saves/<dir>/<rel>` into the local file. */
    String get(String dir, String rel, String local) {
        File part = null;
        try {
            String[] parts = rel.split("/");
            String[] path = new String[2 + parts.length - 1];
            path[0] = FOLDER; path[1] = dir;
            System.arraycopy(parts, 0, path, 2, parts.length - 1);
            String folder = folder(path, false);
            String[] found = folder == null ? null : child(folder, parts[parts.length - 1]);
            if (found == null || found[1].equals("dir")) throw new FileNotFoundException(rel + " is not in the copy");
            byte[] block = new byte[1 << 16];
            File target = new File(local).getAbsoluteFile();
            try (InputStream in = resolver.openInputStream(doc(found[0]))) {
                if (in == null) throw new FileNotFoundException(rel + " can't be opened");
                // A provider can disappear after a successful prefix. Keep the
                // local save until its complete replacement is on the same filesystem.
                part = File.createTempFile(".pocket-ui-save-", ".part", target.getParentFile());
                try (FileOutputStream out = new FileOutputStream(part)) {
                    for (int n; (n = in.read(block)) > 0; ) out.write(block, 0, n);
                    out.getFD().sync();
                }
            }
            java.nio.file.Files.move(part.toPath(), target.toPath(),
                    java.nio.file.StandardCopyOption.ATOMIC_MOVE, java.nio.file.StandardCopyOption.REPLACE_EXISTING);
            part = null;
            return "ok";
        } catch (Exception e) { return failure(e); }
        finally { if (part != null && part.exists() && !part.delete()) android.util.Log.w(TAG, "save copy: could not remove partial replacement"); }
    }

    /**
     * Reads one existing battery save strictly read-only from a SAF-picked tree into a new local
     * file without ever modifying the source or overwriting an existing destination file.
     * Answers "ok", "kept", "too-large", "no-access", "gone", or "error\n<why>".
     */
    String readPickedSave(String rel, String local, long maxBytes) {
        File part = null;
        try {
            if (rel == null || rel.isEmpty()) return "gone";
            String[] parts = rel.replace('\\', '/').split("/");
            for (String p : parts) {
                if (p.isEmpty() || p.equals(".") || p.equals("..")) throw new IOException("Bad relative path: " + rel);
            }
            File target = new File(local).getAbsoluteFile();
            if (target.exists()) return "kept";
            String[] dirParts = new String[parts.length - 1];
            System.arraycopy(parts, 0, dirParts, 0, dirParts.length);
            String parentId = dirParts.length == 0
                    ? DocumentsContract.getTreeDocumentId(tree)
                    : folder(dirParts, false);
            String[] found = parentId == null ? null : child(parentId, parts[parts.length - 1]);
            if (found == null || found[1].equals("dir")) return "gone";
            byte[] block = new byte[1 << 16];
            File parentDir = target.getParentFile();
            if (parentDir != null && !parentDir.exists() && !parentDir.mkdirs()) {
                throw new IOException("Could not create destination directory");
            }
            long total = 0;
            try (InputStream in = resolver.openInputStream(doc(found[0]))) {
                if (in == null) return "gone";
                part = File.createTempFile(".pocket-ui-saf-import-", ".part", parentDir);
                try (FileOutputStream out = new FileOutputStream(part)) {
                    for (int n; (n = in.read(block)) > 0; ) {
                        total += n;
                        if (maxBytes > 0 && total > maxBytes) return "too-large";
                        out.write(block, 0, n);
                    }
                    out.getFD().sync();
                }
            }
            if (total == 0) return "gone";
            if (target.exists()) return "kept";
            try {
                java.nio.file.Files.move(part.toPath(), target.toPath(), java.nio.file.StandardCopyOption.ATOMIC_MOVE);
            } catch (java.nio.file.FileAlreadyExistsException exists) {
                return "kept";
            }
            part = null;
            return "ok";
        } catch (Exception e) { return failure(e); }
        finally { if (part != null && part.exists() && !part.delete()) android.util.Log.w(TAG, "save copy: could not remove partial SAF import"); }
    }
}
