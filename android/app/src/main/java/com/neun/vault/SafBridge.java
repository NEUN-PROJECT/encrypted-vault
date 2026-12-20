package com.neun.vault;

import android.app.Activity;
import android.content.ContentResolver;
import android.content.Intent;
import android.content.UriPermission;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.webkit.MimeTypeMap;

import androidx.core.content.FileProvider;

import java.io.File;
import java.io.IOException;
import java.util.ArrayList;
import java.util.HashMap;

/**
 * Jembatan tipis ke API sistem Android. Semua logika brankas ada di Rust; kelas ini hanya
 * membungkus Storage Access Framework dan FileProvider. Tidak ada kode jaringan.
 */
public final class SafBridge {
    private static Activity act;
    private static ContentResolver cr;
    // Hanya folder yang di-cache (ID dokumen file bisa berubah saat layanan sinkron menulis ulang).
    private static final HashMap<String, String> dirCache = new HashMap<>();
    private static final String SEP = "\u0001";

    private SafBridge() {}

    public static void init(Activity a) {
        act = a;
        cr = a.getContentResolver();
    }

    public static String filesDir() { return act.getFilesDir().getAbsolutePath(); }
    public static String cacheDir() { return act.getCacheDir().getAbsolutePath(); }

    // ------------------------------------------------------------ pemilih
    public static void pickTree(int req) {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION | Intent.FLAG_GRANT_PREFIX_URI_PERMISSION);
        act.startActivityForResult(i, req);
    }

    public static void pickDocuments() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType("*/*");
        i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        act.startActivityForResult(i, MainActivity.REQ_DOCUMENTS);
    }

    public static boolean hasPermission(String tree) {
        for (UriPermission p : cr.getPersistedUriPermissions()) {
            if (p.getUri().toString().equals(tree) && p.isReadPermission() && p.isWritePermission()) return true;
        }
        return false;
    }

    /** Buka file hasil dekripsi lewat FileProvider (izin baca sementara). Mengembalikan pesan galat atau null. */
    public static String viewFile(String path) {
        try {
            File f = new File(path);
            Uri uri = FileProvider.getUriForFile(act, act.getPackageName() + ".files", f);
            String ext = MimeTypeMap.getFileExtensionFromUrl(Uri.fromFile(f).toString());
            String mime = ext == null ? null : MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext.toLowerCase());
            Intent i = new Intent(Intent.ACTION_VIEW);
            i.setDataAndType(uri, mime == null ? "*/*" : mime);
            i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            act.startActivity(i);
            return null;
        } catch (android.content.ActivityNotFoundException e) {
            return "Tidak ada aplikasi yang bisa membuka jenis file ini.";
        } catch (Exception e) {
            return String.valueOf(e);
        }
    }

    // ------------------------------------------------------------ dokumen
    private static String rootDoc(String tree) {
        Uri t = Uri.parse(tree);
        return DocumentsContract.buildDocumentUriUsingTree(t, DocumentsContract.getTreeDocumentId(t)).toString();
    }

    private static String findChild(String parentDoc, String name) {
        Uri p = Uri.parse(parentDoc);
        Uri kids = DocumentsContract.buildChildDocumentsUriUsingTree(p, DocumentsContract.getDocumentId(p));
        try (Cursor c = cr.query(kids, new String[]{DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME}, null, null, null)) {
            if (c == null) return null;
            while (c.moveToNext()) {
                if (name.equals(c.getString(1))) {
                    return DocumentsContract.buildDocumentUriUsingTree(p, c.getString(0)).toString();
                }
            }
        }
        return null;
    }

    /** Dokumen untuk path relatif di bawah pohon; null bila tidak ada dan create=false. */
    public static synchronized String resolve(String tree, String rel, boolean create, boolean dir) throws IOException {
        String cur = rootDoc(tree);
        if (rel == null || rel.isEmpty()) return cur;
        String[] segs = rel.split("/");
        StringBuilder walked = new StringBuilder();
        for (int i = 0; i < segs.length; i++) {
            if (walked.length() > 0) walked.append('/');
            walked.append(segs[i]);
            boolean last = i == segs.length - 1;
            boolean wantDir = !last || dir;
            String key = tree + "|" + walked;
            String child = wantDir ? dirCache.get(key) : null;
            if (child != null && !exists(child)) { dirCache.remove(key); child = null; }
            if (child == null) child = findChild(cur, segs[i]);
            if (child == null) {
                if (!create) return null;
                Uri made = DocumentsContract.createDocument(cr, Uri.parse(cur),
                        wantDir ? DocumentsContract.Document.MIME_TYPE_DIR : "application/octet-stream", segs[i]);
                if (made == null) throw new IOException("gagal membuat " + walked);
                child = made.toString();
            }
            if (wantDir) dirCache.put(key, child);
            cur = child;
        }
        return cur;
    }

    private static boolean exists(String doc) {
        try (Cursor c = cr.query(Uri.parse(doc), new String[]{DocumentsContract.Document.COLUMN_DOCUMENT_ID}, null, null, null)) {
            return c != null && c.getCount() > 0;
        } catch (Exception e) {
            return false;
        }
    }

    private static String row(Cursor c) {
        boolean isDir = DocumentsContract.Document.MIME_TYPE_DIR.equals(c.getString(3));
        return c.getString(0) + SEP + (c.isNull(1) ? 0 : c.getLong(1)) + SEP + (c.isNull(2) ? 0 : c.getLong(2)) + SEP + (isDir ? "1" : "0");
    }

    private static final String[] COLS = {DocumentsContract.Document.COLUMN_DISPLAY_NAME, DocumentsContract.Document.COLUMN_SIZE,
            DocumentsContract.Document.COLUMN_LAST_MODIFIED, DocumentsContract.Document.COLUMN_MIME_TYPE};

    public static String[] list(String dirDoc) {
        Uri p = Uri.parse(dirDoc);
        Uri kids = DocumentsContract.buildChildDocumentsUriUsingTree(p, DocumentsContract.getDocumentId(p));
        ArrayList<String> out = new ArrayList<>();
        try (Cursor c = cr.query(kids, COLS, null, null, null)) {
            if (c != null) while (c.moveToNext()) out.add(row(c));
        }
        return out.toArray(new String[0]);
    }

    public static String stat(String doc) {
        try (Cursor c = cr.query(Uri.parse(doc), COLS, null, null, null)) {
            if (c != null && c.moveToFirst()) return row(c);
        } catch (Exception ignored) { }
        return null;
    }

    /** Mengembalikan file descriptor mentah (kepemilikan pindah ke Rust), atau -1 bila tidak ada. */
    public static int openFd(String doc, String mode) {
        try (ParcelFileDescriptor pfd = cr.openFileDescriptor(Uri.parse(doc), mode)) {
            return pfd == null ? -1 : pfd.detachFd();
        } catch (Exception e) {
            return -1;
        }
    }

    public static boolean delete(String doc) throws IOException {
        try {
            return DocumentsContract.deleteDocument(cr, Uri.parse(doc));
        } catch (Exception e) {
            throw new IOException(e);
        }
    }

    public static String rename(String doc, String newName) throws IOException {
        try {
            Uri r = DocumentsContract.renameDocument(cr, Uri.parse(doc), newName);
            return r == null ? null : r.toString();
        } catch (Exception e) {
            throw new IOException(e);
        }
    }
}
