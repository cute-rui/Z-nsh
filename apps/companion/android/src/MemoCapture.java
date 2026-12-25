package org.znsh.radio;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;
import android.os.Bundle;
import java.io.*;
import org.json.JSONObject;

/** One visible recording. The user can stop, review the destination and save. */
public final class MemoCapture extends Activity {
    private static final int RATE=16000;
    private static volatile boolean busy;
    private static volatile JSONObject result;
    private static File temporary;
    private volatile boolean end;
    private volatile boolean discard;
    private AlertDialog dialog;
    private boolean started;
    private String id;

    static synchronized void launch(Context context,JSONObject data) throws Exception {
        if(busy || result!=null)throw new IllegalStateException();
        busy=true;
        try {
            context.startActivity(new Intent(context,MemoCapture.class)
                .putExtra("id",data.getString("id")).putExtra("title",data.getString("title"))
                .putExtra("stop",data.getString("stop")).putExtra("cancel",data.getString("cancel"))
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        } catch (Exception problem) { busy=false;throw problem; }
    }
    static JSONObject status(){return result;}
    static synchronized void release(String id){
        if(result==null||!id.equals(result.optString("id")))return;
        if(temporary!=null)temporary.delete();
        temporary=null;result=null;busy=false;
    }
    private synchronized void complete(String status,File file){
        if(dialog!=null)dialog.dismiss();
        try{
            JSONObject value=new JSONObject().put("id",id).put("state",status);
            if(file!=null)value.put("path",file.getAbsolutePath());
            temporary=file;
            result=value;
        }catch(Exception ignored){
            if(file!=null)file.delete();
            busy=false;
        }
        finish();
    }
    @Override public void onCreate(Bundle state){
        super.onCreate(state);
        id=getIntent().getStringExtra("id");
        if(state!=null){finish();return;}
        if(checkSelfPermission(Manifest.permission.RECORD_AUDIO)!=PackageManager.PERMISSION_GRANTED){
            requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO},1);
        }else begin();
    }
    @Override public void onRequestPermissionsResult(int request,String[] permissions,int[] grants){
        super.onRequestPermissionsResult(request,permissions,grants);
        if(grants.length==1&&grants[0]==PackageManager.PERMISSION_GRANTED) begin();
        else complete("denied",null);
    }
    @Override protected void onPause(){
        if(started&&!end){discard=true;end=true;}
        super.onPause();
    }
    private void begin(){
        if(started||isFinishing())return;
        started=true;
        dialog=new AlertDialog.Builder(this)
            .setTitle(getIntent().getStringExtra("title")).setMessage("00:00 / 01:00")
            .setPositiveButton(getIntent().getStringExtra("stop"),(d,i)->end=true)
            .setNegativeButton(getIntent().getStringExtra("cancel"),(d,i)->{discard=true;end=true;})
            .setOnCancelListener(d->{discard=true;end=true;}).show();
        new Thread(this::record,"znsh-voice").start();
    }
    private void record(){
        AudioRecord mic=null;
        File file=null;
        String status="failed";
        try{
            int mask=AudioFormat.CHANNEL_IN_MONO,format=AudioFormat.ENCODING_PCM_16BIT;
            int size=AudioRecord.getMinBufferSize(RATE,mask,format);
            if(size<=0)throw new IOException();
            mic=new AudioRecord(MediaRecorder.AudioSource.MIC,RATE,mask,format,Math.max(8192,size*2));
            if(mic.getState()!=AudioRecord.STATE_INITIALIZED)throw new IOException();
            byte[] bytes=new byte[3200];
            file=File.createTempFile("znsh-voice-",".pcm",getCacheDir());
            int total=0,last=0,limit=RATE*2*60;
            try(FileOutputStream stream=new FileOutputStream(file)){
                mic.startRecording();
                if(mic.getRecordingState()!=AudioRecord.RECORDSTATE_RECORDING)throw new IOException();
                while(!end&&total<limit){
                    int got=mic.read(bytes,0,Math.min(bytes.length,limit-total));
                    if(got<=0)throw new IOException();
                    stream.write(bytes,0,got);
                    total+=got;
                    int elapsed=total/(RATE*2);
                    if(elapsed!=last){
                        last=elapsed;
                        runOnUiThread(()->dialog.setMessage(String.format(java.util.Locale.ROOT,
                            "%02d:%02d / 01:00",elapsed/60,elapsed%60)));
                    }
                }
                mic.stop();
                stream.getFD().sync();
            }
            if(total>=3200)status="ready";
        }catch(Exception ignored){}finally{
            if(mic!=null)mic.release();
            end=true;
            if(discard)status="cancelled";
            if(!status.equals("ready")&&file!=null){file.delete();file=null;}
            final File target=file;
            final String outcome=status;
            runOnUiThread(()->complete(outcome,target));
        }
    }
}
