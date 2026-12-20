package org.znsh.radio;

import android.app.*;
import android.content.*;
import android.content.pm.PackageManager;
import android.os.*;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicReference;
import org.json.JSONObject;

/** Foreground lifetime of one explicitly requested connected-camera sequence.
 * Only the Rust camera worker may start a sequence. Android can only stop it. */
public final class IntervalShooting extends Service {
    private static final int NOTICE=62;
    private static final AtomicReference<Run> active=new AtomicReference<>();
    private static final class Run {
        final String id=UUID.randomUUID().toString();
        final ConditionVariable ready=new ConditionVariable();
        final String language;
        volatile long last=SystemClock.elapsedRealtime();
        volatile int left;
        volatile boolean started;
        Run(String language,int left){this.language=language;this.left=left;}
        String text(String en,String zh,String ja){
            return "中文".equals(language)?zh:"日本語".equals(language)?ja:en;
        }
    }
    private Run owner;
    private int shown;
    private PowerManager.WakeLock cpu;
    private final Handler handler=new Handler(Looper.getMainLooper());

    static String command(Context app,JSONObject data)throws Exception{
        if(Build.VERSION.SDK_INT<26)return "{}";
        String action=data.getString("action");
        int count=data.optInt("remaining",0);
        if(action.equals("start")){
            if(count<2||count>10000||Looper.myLooper()==Looper.getMainLooper())return "{}";
            if(Build.VERSION.SDK_INT>=33 && app.checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                !=PackageManager.PERMISSION_GRANTED)return "{}";
            NotificationManager notifications=app.getSystemService(NotificationManager.class);
            if(!notifications.areNotificationsEnabled())return "{}";
            Run job=new Run(data.optString("language"),count);
            if(!active.compareAndSet(null,job))return "{}";
            try {
                app.startForegroundService(new Intent(app,IntervalShooting.class).setAction(job.id));
                if(job.ready.block(4000)&&job.started&&active.get()==job)
                    return new JSONObject().put("id",job.id).toString();
            }catch(RuntimeException ignored){}
            active.compareAndSet(job,null);
            return "{}";
        }
        Run job=active.get();
        if(job==null||!job.id.equals(data.optString("id")))return "{}";
        if(action.equals("end")){
            active.compareAndSet(job,null);
            return "{}";
        }
        if(!action.equals("poll")||!job.started||count<1||count>job.left)return "{}";
        job.left=count;
        job.last=SystemClock.elapsedRealtime();
        return new JSONObject().put("active",true).toString();
    }

    private Notification notification(Run run){
        Intent stop=new Intent(this,IntervalShooting.class).setAction("stop."+run.id);
        PendingIntent cancel=PendingIntent.getService(this,0,stop,PendingIntent.FLAG_IMMUTABLE);
        Intent open=getPackageManager().getLaunchIntentForPackage(getPackageName());
        Notification.Builder n=Transfers.notification(this,"camera")
            .setSmallIcon(android.R.drawable.ic_menu_camera).setOngoing(true)
            .setContentTitle(run.text("Interval shooting","间隔拍摄中","インターバル撮影中"))
            .setContentText(run.text("Shots remaining","剩余张数","残り枚数")+" · "+run.left)
            .addAction(new Notification.Action.Builder(android.R.drawable.ic_menu_close_clear_cancel,
                run.text("Stop","停止","停止"),cancel).build());
        if(open!=null)n.setContentIntent(PendingIntent.getActivity(this,NOTICE,open,PendingIntent.FLAG_IMMUTABLE));
        shown=run.left;
        return n.build();
    }
    private long renewed;
    private final Runnable heartbeat=new Runnable(){
        @Override public void run(){
            long now=SystemClock.elapsedRealtime();
            if(owner==null||active.get()!=owner||now-owner.last>90_000){
                end();return;
            }
            try{
                NotificationManager nm=getSystemService(NotificationManager.class);
                NotificationChannel channel=nm.getNotificationChannel("camera");
                if(!nm.areNotificationsEnabled()||channel==null||channel.getImportance()==NotificationManager.IMPORTANCE_NONE){
                    end();return;
                }
                if(now-renewed>=60_000){
                    cpu.acquire(120_000);
                    renewed=now;
                }
                if(shown!=owner.left)nm.notify(NOTICE,notification(owner));
                handler.postDelayed(this,500);
            }catch(RuntimeException denied){end();}
        }
    };
    @Override public int onStartCommand(Intent intent,int flags,int startId){
        String action=intent==null?"":intent.getAction();
        if(owner!=null&&("stop."+owner.id).equals(action)){
            end();return START_NOT_STICKY;
        }
        Run job=active.get();
        if(job==null||!job.id.equals(action)){
            if(owner==null)stopSelfResult(startId);
            return START_NOT_STICKY;
        }
        cleanup();
        owner=job;
        try{
            startForeground(NOTICE,notification(job));
            if(getSystemService(NotificationManager.class).getNotificationChannel("camera").getImportance()
                ==NotificationManager.IMPORTANCE_NONE)throw new IllegalStateException();
            cpu=getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK,"znsh:Interval");
            cpu.setReferenceCounted(false);
            cpu.acquire(120_000);
            renewed=SystemClock.elapsedRealtime();
            job.started=true;
            handler.postDelayed(heartbeat,500);
        }catch(RuntimeException denied){end();}
        finally{job.ready.open();}
        return START_NOT_STICKY;
    }
    private void cleanup(){
        handler.removeCallbacks(heartbeat);
        if(owner!=null)active.compareAndSet(owner,null);
        owner=null;
        if(cpu!=null&&cpu.isHeld())cpu.release();
        cpu=null;
    }
    private void end(){cleanup();stopForeground(STOP_FOREGROUND_REMOVE);stopSelf();}
    @Override public void onTaskRemoved(Intent rootIntent){end();}
    @Override public void onDestroy(){cleanup();super.onDestroy();}
    @Override public IBinder onBind(Intent i){return null;}
}
