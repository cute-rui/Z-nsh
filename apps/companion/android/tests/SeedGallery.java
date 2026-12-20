package org.znsh.galleryfixture;

import android.app.Activity;
import android.app.Instrumentation;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.os.Bundle;
import java.io.*;

/** Only included in a separate disposable instrumentation APK on the CI emulator. */
public final class SeedGallery extends Instrumentation {
    @Override public void onCreate(Bundle args) {
        super.onCreate(args);
        start();
    }

    private File find(File parent, int depth) {
        File db = new File(parent, "Library/.znsh/library.db");
        if (db.isFile()) return db.getParentFile().getParentFile();
        if (depth > 0) {
            File[] children = parent.listFiles(File::isDirectory);
            if (children != null) for (File child : children) {
                File root = find(child, depth - 1);
                if (root != null) return root;
            }
        }
        return null;
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        try {
            File root = find(getTargetContext().getFilesDir(), 4);
            if (root == null) throw new IOException("No indexed library");
            File folder = new File(root,"PR gallery");
            if (!folder.mkdir()) throw new IOException("Expected a fresh emulator");
            Bitmap image = Bitmap.createBitmap(256,192,Bitmap.Config.ARGB_8888);
            // The preceding share test imported one file.
            for (int i=1; i<1000; i++) {
                image.eraseColor(Color.rgb((i * 23) % 256, (i * 139) % 256, i / 4));
                File file = new File(folder, "PR-chart-" + i + ".jpg");
                try (OutputStream sink = new FileOutputStream(file)) {
                    if (!image.compress(Bitmap.CompressFormat.JPEG, 92, sink))
                        throw new IOException("JPEG encoding failed");
                }
            }
            image.recycle();
            result.putInt("seeded",999);
            finish(Activity.RESULT_OK,result);
        } catch (Exception e) {
            result.putString("failed",e.toString());
            finish(Activity.RESULT_CANCELED,result);
        }
    }
}
