package org.znsh.galleryfixture;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import org.json.JSONObject;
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

    private void verifySessionPrivacy() throws Exception {
        Context app=getTargetContext();
        java.lang.reflect.Method command=app.getClassLoader().loadClass("org.znsh.radio.CameraRadio")
            .getMethod("command",Context.class,String.class);
        JSONObject request=new JSONObject().put("operation","sessionHealth")
            .put("enabled",true).put("clear",true);
        command.invoke(null,app,request.toString());
        request.put("clear",false);
        JSONObject totals=new JSONObject();
        for(int attempt=0;attempt<50&&totals.length()==0;attempt++){
            Thread.sleep(50);
            totals=new JSONObject((String)command.invoke(null,app,request.toString()));
        }
        if(totals.length()!=4)throw new IOException("Unexpected process details");
        for(String key:new String[]{"known","crashes","anrs","missing"})
            if(totals.getInt(key)!=0)throw new IOException("Counted a running process");
        request.put("enabled",false);
        if(!"{}".equals(command.invoke(null,app,request.toString())))throw new IOException("Still reporting");
        for(int i=0;i<50;i++){
            if(app.getSharedPreferences("znsh-exits-v1",Context.MODE_PRIVATE).getAll().isEmpty())return;
            Thread.sleep(50);
        }
        throw new IOException("Process records not removed");
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        try {
            verifySessionPrivacy();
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
