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

    private JSONObject store(String action,String scope,boolean registry,JSONObject data,String forget) throws Exception {
        Context app=getTargetContext();
        java.lang.reflect.Method command=app.getClassLoader().loadClass("org.znsh.radio.CameraRadio")
            .getMethod("command",Context.class,String.class);
        JSONObject request=new JSONObject().put("operation","cameraStore").put("action",action)
            .put("scope",scope).put("registry",registry).put("data",data).put("forget",forget);
        return new JSONObject((String)command.invoke(null,app,request.toString()));
    }

    private void reopenAsPreviousVersion() throws Exception {
        // Run the shipping downgrade on the instrumented DB. The next read
        // must execute the forward migration and Room's own schema check.
        ClassLoader loader=getTargetContext().getClassLoader();
        Class<?> type=loader.loadClass("org.znsh.radio.CameraStore");
        java.lang.reflect.Field singleton=type.getDeclaredField("instance");
        singleton.setAccessible(true);
        Object room=singleton.get(null);
        Object helper=type.getMethod("getOpenHelper").invoke(room);
        Object db=loader.loadClass("androidx.sqlite.db.SupportSQLiteOpenHelper")
            .getMethod("getWritableDatabase").invoke(helper);
        Class<?> sql=loader.loadClass("androidx.sqlite.db.SupportSQLiteDatabase");
        Object downgrade=type.getField("DOWNGRADE").get(null);
        sql.getMethod("beginTransaction").invoke(db);
        try {
            loader.loadClass("androidx.room.migration.Migration").getMethod("migrate",sql).invoke(downgrade,db);
            sql.getMethod("setVersion",int.class).invoke(db,1);
            sql.getMethod("setTransactionSuccessful").invoke(db);
        } finally {
            sql.getMethod("endTransaction").invoke(db);
        }
        type.getMethod("close").invoke(room);
        singleton.set(null,null);
    }

    private void verifyCameraStore() throws Exception {
        String a=String.format("%064d",1),b=String.format("%064d",2),registry=String.format("%064d",3);
        JSONObject devices=new JSONObject("{\"cameras\":{\"one\":{\"alias\":\"テスト\"}},\"presets\":{\"夜景\":{\"1\":25}}}");
        JSONObject queue=new JSONObject("{\"pending\":[{\"handle\":4294967294,\"bytes\":5000}],"
            +"\"failed\":[{\"handle\":4,\"bytes\":100}],\"history\":[{\"time\":1}],\"paused\":true}");
        if(store("write",registry,true,devices,null).has("error")||store("write",a,false,queue,null).has("error"))
            throw new IOException("Failed to save camera state");
        org.json.JSONArray receipts=new org.json.JSONArray();
        String token="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        for(int i=0;i<32000;i++) receipts.put(token+i);
        queue.put("receipts",receipts);
        if(store("write",b,false,queue,null).has("error")) throw new IOException("Receipt storage failed");
        queue.remove("history"); // Force an exception after the deletes and partial inserts.
        if(!store("write",a,false,queue,null).has("error")) throw new IOException("Malformed queue accepted");
        reopenAsPreviousVersion();
        JSONObject original=store("read",a,false,null,null).getJSONObject("data");
        if(original.getJSONArray("pending").getJSONObject(0).getLong("handle")!=4294967294L
            || original.getJSONArray("failed").length()!=1 || original.getJSONArray("history").length()!=1
            || !original.getBoolean("paused") || original.has("receipts"))
            throw new IOException("Rollback or queue isolation failed");
        JSONObject restored=store("read",registry,true,null,null).getJSONObject("data");
        if(!restored.getJSONObject("cameras").getJSONObject("one").getString("alias").equals("テスト")
            ||restored.getJSONObject("presets").getJSONObject("夜景").getInt("1")!=25)
            throw new IOException("Registry changed");
        devices.put("cameras",new JSONObject());
        if(store("write",registry,true,devices,a).has("error") || store("read",a,false,null,null).has("data"))
            throw new IOException("Forgotten queue survived");
        org.json.JSONArray saved=store("read",b,false,null,null).getJSONObject("data").getJSONArray("receipts");
        if(saved.length()!=32000 || !saved.getString(31999).equals(token+31999)) throw new IOException("Incomplete receipts");
        if(store("write",registry,true,devices,b).has("error")) throw new IOException("Queue cleanup failed");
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

    private void checkExternalIsolation() throws Exception {
        Context app = getTargetContext();
        java.lang.reflect.Method command = app.getClassLoader().loadClass("org.znsh.radio.CameraRadio")
            .getMethod("command", Context.class, String.class);
        JSONObject query = new JSONObject().put("operation", "externalList");
        JSONObject list = new JSONObject((String) command.invoke(null, app, query.toString()));
        // The emulator has built-in cameras but no physical VideoStreaming input.
        if (list.getJSONArray("usb").length() != 0 || list.getJSONArray("devices").length() != 0)
            throw new IOException("Unexpected external camera");
        query.put("id", "uvc:99999:99999:99999");
        for (String action : new String[]{"directOpen", "directAccess"}) {
            query.put("operation", action);
            JSONObject response = new JSONObject((String) command.invoke(null, app, query.toString()));
            if (!response.has("error") || response.has("fd")) throw new IOException("Unexpected USB grant");
        }
        query.put("operation", "directRunning").put("ticket", 1);
        if (new JSONObject((String) command.invoke(null, app, query.toString())).getBoolean("running"))
            throw new IOException("Unexpected active video lease");
    }

    private void checkNotificationLanguages() throws Exception {
        Context app = getTargetContext();
        java.lang.reflect.Method command = app.getClassLoader().loadClass("org.znsh.radio.CameraRadio")
            .getMethod("command",Context.class,String.class);
        android.app.NotificationManager manager = app.getSystemService(android.app.NotificationManager.class);
        String[][] locales = {
            {"中文","相机伴侣","重试","传输"},
            {"日本語","カメラコンパニオン","再試行","転送"},
            {"English","Camera companion","Retry","Transfers"}
        };
        for (String[] row : locales) {
            String device = "fixture-" + row[0];
            try {
                JSONObject request = new JSONObject().put("operation","finished").put("outcome","failed")
                    .put("language",row[0]).put("device",device);
                String result = (String)command.invoke(null,app,request.toString());
                if (new JSONObject(result).has("error")) throw new IOException("Cannot post transfer failure");
                boolean found = false;
                for (int attempt=0; attempt<40 && !found; attempt++) {
                    for (android.service.notification.StatusBarNotification item : manager.getActiveNotifications()) {
                        if (item.getId()!=49 || !device.equals(item.getTag())) continue;
                        android.app.Notification note = item.getNotification();
                        if (!row[1].contentEquals(note.extras.getCharSequence(android.app.Notification.EXTRA_TITLE))
                            || !row[2].contentEquals(note.actions[0].title)
                            || !row[3].contentEquals(manager.getNotificationChannel("transfer").getName()))
                            throw new IOException("Incorrect transfer notification language");
                        found = true;
                    }
                    if (!found) Thread.sleep(100);
                }
                if (!found) throw new IOException("Missing transfer notification");
            } finally {
                manager.cancel(device,49);
            }
        }
    }

    private void checkStopAction() throws Exception {
        Context app=getTargetContext();
        java.lang.reflect.Method command=app.getClassLoader().loadClass("org.znsh.radio.CameraRadio")
            .getMethod("command",Context.class,String.class);
        android.content.pm.ServiceInfo service=app.getPackageManager().getServiceInfo(
            new android.content.ComponentName(app,"org.znsh.radio.IntervalShooting"),0);
        if(service.exported||service.getForegroundServiceType()!=android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
            throw new IOException("Unexpected interval service permissions");
        android.content.Intent launcher=app.getPackageManager().getLaunchIntentForPackage(app.getPackageName());
        launcher.addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK);
        Activity host=startActivitySync(launcher);
        try{
            waitForIdleSync();
            JSONObject message=new JSONObject().put("operation","intervalService")
                .put("action","start").put("remaining",5);
            String response=(String)command.invoke(null,app,message.toString());
            message.put("id",new JSONObject(response).getString("id")).put("action","poll");
            if(!new JSONObject((String)command.invoke(null,app,message.toString())).optBoolean("active"))
                throw new IOException("Foreground sequence not running");
            android.app.NotificationManager manager=app.getSystemService(android.app.NotificationManager.class);
            boolean tapped=false;
            for(int attempt=0;attempt<60;attempt++){
                for(android.service.notification.StatusBarNotification item:manager.getActiveNotifications()){
                    if(item.getId()==62&&!tapped){
                        item.getNotification().actions[0].actionIntent.send();
                        tapped=true;
                    }
                }
                if(tapped && !new JSONObject((String)command.invoke(null,app,message.toString())).optBoolean("active"))return;
                Thread.sleep(100);
            }
            throw new IOException("Stop action did not end foreground sequence");
        }finally{runOnMainSync(host::finish);}
    }

    // Use Android's real PackageManager against the signing identity of the
    // installed app. This never calls the installer or requests permission.
    private void checkUpdateCandidates(Bundle result) throws Exception {
        Context app = getTargetContext();
        long current = app.getPackageManager().getPackageInfo(app.getPackageName(), 0).getLongVersionCode();
        java.lang.reflect.Method command = app.getClassLoader().loadClass("org.znsh.radio.CameraRadio")
            .getMethod("command", Context.class, String.class);
        String requestProduct = new JSONObject().put("operation", "installedProduct").toString();
        JSONObject identity = new JSONObject((String)command.invoke(null, app, requestProduct));
        if (!app.getPackageName().equals(identity.getString("id")) || identity.getLong("build") != current)
            throw new IOException("App update selection uses the wrong product or build");
        java.lang.reflect.Method verify = app.getClassLoader().loadClass("org.znsh.radio.ReleaseInstaller")
            .getDeclaredMethod("verify", Context.class, JSONObject.class);
        verify.setAccessible(true);
        File dir = new File(app.getCacheDir(), "signed-updates");
        if (!dir.mkdir()) throw new IOException("Expected a clean staging folder");
        int tested = 0;
        try {
            for (String test : new String[]{"newer", "same", "other", "unrelated", "build", "changed"}) {
                String name = ("build".equals(test) || "changed".equals(test)) ? "newer" : test;
                byte[] bytes;
                try (InputStream in = getContext().getAssets().open(name + ".apk");
                     ByteArrayOutputStream out = new ByteArrayOutputStream()) {
                    byte[] part = new byte[8192];
                    int n;
                    while ((n = in.read(part)) != -1) out.write(part, 0, n);
                    bytes = out.toByteArray();
                }
                byte[] hash = java.security.MessageDigest.getInstance("SHA-256").digest(bytes);
                // Leave the candidate itself valid so the independent digest
                // check is the only reason for rejecting a changed download.
                if ("changed".equals(test)) hash[0] ^= 1;
                String digest = String.format(java.util.Locale.ROOT, "%064x", new java.math.BigInteger(1, hash));
                File apk = new File(dir, digest + ".apk");
                java.nio.file.Files.write(apk.toPath(), bytes);
                long build = "same".equals(test) ? current : current + ("build".equals(test) ? 2 : 1);
                JSONObject request = new JSONObject().put("path", apk.getPath()).put("digest", digest).put("build", build);
                try {
                    Object candidate = verify.invoke(null, app, request);
                    if (!"newer".equals(test) || !apk.getCanonicalFile().equals(candidate))
                        throw new IOException("Accepted wrong update " + test);
                } catch (java.lang.reflect.InvocationTargetException failure) {
                    if ("newer".equals(test) || !(failure.getCause() instanceof SecurityException))
                        throw new IOException("Unexpected package result " + test + " " + failure.getCause());
                } finally {
                    if (!apk.delete()) throw new IOException("Cannot remove candidate");
                }
                tested++;
            }
        } finally {
            if (!dir.delete()) throw new IOException("Cannot remove fixture directory");
        }
        result.putInt("updateCandidates", tested);
    }

    private void verifyBayerChart(Bundle result) throws Exception {
        Context app=getTargetContext();
        File file=File.createTempFile("bayer-", ".dng",app.getCacheDir());
        try {
            try (InputStream in=getContext().getAssets().open("chart.dng");FileOutputStream out=new FileOutputStream(file)){
                byte[] buf=new byte[8192];
                int count;
                while((count=in.read(buf))!=-1)out.write(buf,0,count);
            }
            long original=file.length();
            java.lang.reflect.Method command=app.getClassLoader().loadClass("org.znsh.radio.CameraRadio")
                .getMethod("command",Context.class,String.class);
            JSONObject request=new JSONObject().put("operation","decodeStill").put("file",file.getAbsolutePath()).put("edge",0);
            JSONObject reply=new JSONObject((String)command.invoke(null,app,request.toString()));
            if(reply.has("error"))throw new IOException("Bayer DNG: "+reply.getString("error"));
            File preview=new File(reply.getString("path"));
            try {
                Bitmap image=android.graphics.BitmapFactory.decodeFile(preview.getPath());
                if(image==null)throw new IOException("No Bayer preview");
                try{
                    if(image.getWidth()!=160||image.getHeight()!=96 || file.length()!=original ||
                        Color.green(image.getPixel(16,16))>=Color.green(image.getPixel(144,16)))
                        throw new IOException("DNG sample geometry or ramp changed");
                    result.putString("bayer","160x96");
                }finally{image.recycle();}
            }finally{preview.delete();}
        }finally{file.delete();}
    }

    private static void chunk(DataOutputStream stream,String name,byte[] bytes) throws IOException {
        byte[] key=name.getBytes("US-ASCII");
        java.util.zip.CRC32 crc=new java.util.zip.CRC32();
        crc.update(key);
        crc.update(bytes);
        stream.writeInt(bytes.length);
        stream.write(key);
        stream.write(bytes);
        stream.writeInt((int)crc.getValue());
    }

    // Emit a 100 MP grayscale PNG one line at a time. Never allocate a
    // full-resolution fixture bitmap in the application under measurement.
    private void verifyLargeStill(Bundle result) throws Exception {
        Context app=getTargetContext();
        File file=File.createTempFile("chart-", ".png",app.getCacheDir());
        try {
            try (DataOutputStream out=new DataOutputStream(new FileOutputStream(file))){
                out.writeLong(0x89504e470d0a1a0aL);
                byte[] header=java.nio.ByteBuffer.allocate(13).putInt(10000).putInt(10000).put((byte)8).array();
                chunk(out,"IHDR",header);
                ByteArrayOutputStream compressed=new ByteArrayOutputStream();
                try(java.util.zip.DeflaterOutputStream rows=new java.util.zip.DeflaterOutputStream(compressed)){
                    byte[] line=new byte[10001];
                    java.util.Arrays.fill(line,1,5001,(byte)36);
                    java.util.Arrays.fill(line,5001,10001,(byte)210);
                    for(int i=0;i<10000;i++)rows.write(line);
                }
                chunk(out,"IDAT",compressed.toByteArray());
                chunk(out,"IEND",new byte[0]);
            }
            java.lang.reflect.Method command=app.getClassLoader().loadClass("org.znsh.radio.CameraRadio")
                .getMethod("command",Context.class,String.class);
            for (int edge:new int[]{256,2048,3072}) {
                JSONObject request=new JSONObject().put("operation","decodeStill")
                    .put("file",file.getAbsolutePath()).put("edge",edge);
                JSONObject reply=new JSONObject((String)command.invoke(null,app,request.toString()));
                if(reply.getInt("width")!=10000||reply.getInt("height")!=10000)throw new IOException("Lost source size");
                File preview=new File(reply.getString("path"));
                try {
                    android.graphics.BitmapFactory.Options bounds=new android.graphics.BitmapFactory.Options();
                    bounds.inJustDecodeBounds=true;
                    android.graphics.BitmapFactory.decodeFile(preview.getPath(),bounds);
                    int w=bounds.outWidth;
                    long budget=Math.min(12000000L,Runtime.getRuntime().maxMemory()/12);
                    if(w<=0 || w>edge || bounds.outHeight!=w || ((long)edge*edge<=budget && w!=edge))
                        throw new IOException("Unexpected sampled size");
                    result.putInt("edge"+edge,w);
                }finally{if(!preview.delete())throw new IOException("Cannot retire preview");}
            }
            java.lang.reflect.Method sample=app.getClassLoader().loadClass("org.znsh.radio.StillDecoder")
                .getDeclaredMethod("sampled",File.class,int.class,int[].class);
            sample.setAccessible(true);
            int[] size=new int[2];
            Bitmap bitmap=(Bitmap)sample.invoke(null,file,2048,size);
            try {
                int w=bitmap.getWidth();
                if (size[0]!=10000 || size[1]!=10000 || w>2048 ||
                    Color.red(bitmap.getPixel(0,0))>=Color.red(bitmap.getPixel(w-1,0)))
                    throw new IOException("Invalid sampled image");
                result.putInt("legacySample",w);
            }finally{bitmap.recycle();}
            result.putLong("afterStillPssKiB",android.os.Debug.getPss());
        }finally{file.delete();}
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        try {
            checkExternalIsolation();
            verifySessionPrivacy();
            checkUpdateCandidates(result);
            verifyLargeStill(result);
            verifyBayerChart(result);
            verifyCameraStore();
            checkNotificationLanguages();
            checkStopAction();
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
