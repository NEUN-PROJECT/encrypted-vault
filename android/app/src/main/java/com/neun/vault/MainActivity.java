package com.neun.vault;

import android.content.ClipData;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.view.WindowManager;

import com.google.androidgamesdk.GameActivity;

import java.util.ArrayList;

public class MainActivity extends GameActivity {
    static final int REQ_VAULT_TREE = 1;
    static final int REQ_EXPORT_TREE = 2;
    static final int REQ_DOCUMENTS = 10;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // Blokir screenshot dan pratinjau di daftar aplikasi terbaru.
        getWindow().setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE);
        super.onCreate(savedInstanceState);
    }

    @Override
    protected void onStop() {
        super.onStop();
        nativeOnStop();
    }

    @Override
    protected void onResume() {
        super.onResume();
        nativeOnResume();
    }

    @Override
    protected void onActivityResult(int req, int res, Intent data) {
        super.onActivityResult(req, res, data);
        if (res != RESULT_OK || data == null) return;
        if (req == REQ_VAULT_TREE || req == REQ_EXPORT_TREE) {
            Uri u = data.getData();
            if (u == null) return;
            if (req == REQ_VAULT_TREE) {
                getContentResolver().takePersistableUriPermission(u,
                        Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            }
            nativeOnTree(req, u.toString(), treeLabel(u));
        } else if (req == REQ_DOCUMENTS) {
            ArrayList<Uri> uris = new ArrayList<>();
            ClipData clip = data.getClipData();
            if (clip != null) for (int i = 0; i < clip.getItemCount(); i++) uris.add(clip.getItemAt(i).getUri());
            else if (data.getData() != null) uris.add(data.getData());
            String[] us = new String[uris.size()], names = new String[uris.size()];
            long[] sizes = new long[uris.size()];
            for (int i = 0; i < us.length; i++) {
                us[i] = uris.get(i).toString();
                names[i] = "berkas";
                try (Cursor c = getContentResolver().query(uris.get(i), new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE}, null, null, null)) {
                    if (c != null && c.moveToFirst()) {
                        if (!c.isNull(0)) names[i] = c.getString(0);
                        if (!c.isNull(1)) sizes[i] = c.getLong(1);
                    }
                }
            }
            nativeOnDocuments(us, names, sizes);
        }
    }

    private String treeLabel(Uri tree) {
        try {
            Uri doc = DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree));
            try (Cursor c = getContentResolver().query(doc, new String[]{DocumentsContract.Document.COLUMN_DISPLAY_NAME}, null, null, null)) {
                if (c != null && c.moveToFirst() && !c.isNull(0)) return c.getString(0);
            }
        } catch (Exception ignored) { }
        return "Folder terpilih";
    }

    private static native void nativeOnTree(int req, String uri, String label);
    private static native void nativeOnDocuments(String[] uris, String[] names, long[] sizes);
    private static native void nativeOnStop();
    private static native void nativeOnResume();
}
