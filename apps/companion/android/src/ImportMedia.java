package org.znsh.radio;

import android.app.Activity;
import android.content.*;
import android.database.Cursor;
import android.net.Uri;
import android.os.*;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import java.io.*;
import java.util.*;
import org.json.JSONObject;

/** Only the system picker grants access. No directory or general media permission. */
public final class ImportMedia extends Activity {
    private static final int MAX_ITEMS = 250;
    private static final long RESERVE = 256L << 20;
    private static volatile JSONObject pending;
    private static volatile boolean busy;
    private static File batch;
    private boolean copying;

    static synchronized void open(Context context, boolean photos) {
        if (busy || pending != null) return;
        busy=true;
        try {
            context.startActivity(new Intent(context, ImportMedia.class)
                .putExtra("photos", photos).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        } catch (RuntimeException e) {
            busy=false;
            throw e;
        }
    }
    static JSONObject status() throws Exception {
        if (busy) return new JSONObject().put("busy",true);
        return pending;
    }
    static synchronized void release(String id) {
        if (busy || pending == null || !pending.optString("id").equals(id)) return;
        pending=null;
        if (batch != null) {
            File[] entries=batch.listFiles();
            if (entries != null) for (File file:entries) file.delete();
            batch.delete();
            batch=null;
        }
    }
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        if (state != null) return;
        boolean photos=getIntent().getBooleanExtra("photos",false);
        Intent pick;
        if (photos && Build.VERSION.SDK_INT>=33) {
            pick=new Intent(MediaStore.ACTION_PICK_IMAGES)
                .putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX,Math.min(MAX_ITEMS,MediaStore.getPickImagesMaxLimit()));
        } else {
            pick=new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                .setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE,true);
            if (photos) pick.putExtra(Intent.EXTRA_MIME_TYPES,new String[]{"image/*","video/*"});
        }
        try { startActivityForResult(pick,1); }
        catch (ActivityNotFoundException e) { busy=false;finish(); }
    }

    private String filename(Uri uri) throws Exception {
        if (!"content".equals(uri.getScheme())) throw new IOException();
        try (Cursor c=getContentResolver().query(uri,new String[]{OpenableColumns.DISPLAY_NAME},null,null,null)) {
            if (c==null || !c.moveToFirst()) throw new IOException();
            String name=c.getString(0);
            if (name==null || name.startsWith(".") || name.length()>220 ||
                !name.matches("(?i)[^/\\\\:\\p{Cntrl}]+\\.(jpe?g|mpo|nefx?|nrw|dng|cr[23]|arw|rw2|raf|orf|heif|heic|bmp|png|tiff?|webp|mov|mp4|avi|m4v|mkv|wav|nxs)")) {
                throw new IOException();
            }
            return name;
        }
    }

    private void collect(List<Uri> list) {
        JSONObject result=new JSONObject();
        try {
            String id=UUID.randomUUID().toString();
            result.put("id",id);
            if (list.isEmpty() || list.size()>MAX_ITEMS) throw new IOException();
            batch=new File(getCacheDir(),"picker-"+id);
            if (!batch.mkdir()) throw new IOException();
            byte[] buffer=new byte[128*1024];
            long bytes=0;
            Set<String> names=new HashSet<>();
            for (Uri uri:list) {
                String name=filename(uri);
                if (!names.add(name.toLowerCase(Locale.ROOT))) throw new IOException();
                File dest=new File(batch,name);
                if (!dest.createNewFile()) throw new IOException();
                try (InputStream input=getContentResolver().openInputStream(uri);
                     FileOutputStream output=new FileOutputStream(dest)) {
                    if (input==null) throw new IOException();
                    long remaining=0;
                    int n;
                    while ((n=input.read(buffer))!=-1) {
                        if (remaining<n) remaining=batch.getUsableSpace()-RESERVE-bytes;
                        if (remaining<n) throw new IOException();
                        output.write(buffer,0,n);
                        bytes+=n;
                        remaining-=2L*n;
                    }
                    output.getFD().sync();
                    if (dest.length()==0) throw new IOException();
                }
            }
            result.put("count",list.size()).put("bytes",bytes).put("source",batch.getAbsolutePath());
        } catch (Exception ignored) {
            try { result.put("failed",true); } catch (Exception impossible) {}
        } finally {
            pending=result;
            busy=false;
            runOnUiThread(this::finish);
        }
    }
    @Override protected void onActivityResult(int request,int code,Intent data) {
        super.onActivityResult(request,code,data);
        if (request!=1 || code!=RESULT_OK || data==null) { busy=false;finish();return; }
        ArrayList<Uri> uris=new ArrayList<>();
        ClipData clip=data.getClipData();
        if (clip!=null && clip.getItemCount()<=MAX_ITEMS) {
            for (int i=0;i<clip.getItemCount();i++) uris.add(clip.getItemAt(i).getUri());
        } else if (clip==null && data.getData()!=null) uris.add(data.getData());
        copying=true;
        new Thread(()->collect(uris),"znsh-picker").start();
    }
    @Override protected void onDestroy() {
        if (!copying && isFinishing()) busy=false;
        super.onDestroy();
    }
}
