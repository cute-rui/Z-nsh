package org.znsh.radio;

import android.app.*;
import android.content.*;
import android.os.*;

public final class Transfers extends Service {
    @Override public IBinder onBind(Intent i) { return null; }
    @Override public int onStartCommand(Intent i, int flags, int startId) {
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (Build.VERSION.SDK_INT >= 26) {
            manager.createNotificationChannel(new NotificationChannel("transfer", "Transfers", NotificationManager.IMPORTANCE_LOW));
            manager.createNotificationChannel(new NotificationChannel("camera", "Camera events", NotificationManager.IMPORTANCE_DEFAULT));
            manager.createNotificationChannel(new NotificationChannel("system", "System notices", NotificationManager.IMPORTANCE_DEFAULT));
        }
        Notification.Builder builder = Build.VERSION.SDK_INT >= 26
            ? new Notification.Builder(this, "transfer") : new Notification.Builder(this);
        Intent launch = getPackageManager().getLaunchIntentForPackage(getPackageName());
        if (launch != null) {
            builder.setContentIntent(PendingIntent.getActivity(this, 0, launch,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
        }
        int percent = i == null ? 0 : i.getIntExtra("percent", 0);
        startForeground(47, builder.setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle("Camera companion").setContentText("Downloading camera files")
            .setOngoing(true).setOnlyAlertOnce(true).setProgress(100, percent, percent == 0).build());
        return START_NOT_STICKY;
    }
    @Override public void onTimeout(int startId, int type) { stopSelf(); }
}
