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

    @Override public void onStart() {
        Bundle result = new Bundle();
        try {
            verifySessionPrivacy();
            verifyCameraStore();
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
