package org.znsh.radio;

import android.app.*;
import android.content.*;
import android.content.pm.PackageManager;
import android.os.*;

public final class Transfers extends Service {
    // The primary controller owns this flag. Parallel downloads still need
    // their foreground progress notification and errors remain actionable.
    static volatile boolean shooting;

    @Override public IBinder onBind(Intent i) { return null; }

    private static PendingIntent tasks(Context ctx, String retry) {
        Intent intent = new Intent(ctx, OpenTransfers.class);
        if (retry != null) intent.putExtra("retry", retry);
        return PendingIntent.getActivity(ctx, retry == null ? 0 : retry.hashCode(), intent,
            PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    private static Notification.Builder notification(Context ctx) {
        return notification(ctx,"transfer");
    }

    private static Notification.Builder notification(Context ctx, String channel) {
        NotificationManager manager = ctx.getSystemService(NotificationManager.class);
        if (Build.VERSION.SDK_INT >= 26) {
            manager.createNotificationChannel(new NotificationChannel("transfer", "Transfers", NotificationManager.IMPORTANCE_LOW));
            manager.createNotificationChannel(new NotificationChannel("camera", "Camera events", NotificationManager.IMPORTANCE_DEFAULT));
            manager.createNotificationChannel(new NotificationChannel("system", "System notices", NotificationManager.IMPORTANCE_DEFAULT));
        }
        Notification.Builder builder = Build.VERSION.SDK_INT >= 26
            ? new Notification.Builder(ctx, channel) : new Notification.Builder(ctx);
        return builder.setContentTitle("Camera companion").setVisibility(Notification.VISIBILITY_PRIVATE)
            .setOnlyAlertOnce(true).setContentIntent(tasks(ctx, null));
    }

    static synchronized void notice(Context ctx, String build, boolean recordingUnknown) {
        boolean camera = build.isEmpty();
        if (!camera && (!build.matches("[0-9]{1,19}") || shooting)) return;
        if (Build.VERSION.SDK_INT >= 33 && ctx.checkSelfPermission("android.permission.POST_NOTIFICATIONS") != PackageManager.PERMISSION_GRANTED) return;
        NotificationManager manager = ctx.getSystemService(NotificationManager.class);
        if (!manager.areNotificationsEnabled()) return;
        SharedPreferences sent = ctx.getSharedPreferences("notices", Context.MODE_PRIVATE);
        if (!camera && build.equals(sent.getString("update",""))) return;
        String channel = camera ? "camera" : "system";
        Notification.Builder builder = notification(ctx,channel);
        if (Build.VERSION.SDK_INT >= 26 && manager.getNotificationChannel(channel).getImportance()==NotificationManager.IMPORTANCE_NONE) return;
        String message = camera
            ? (recordingUnknown ? "Camera disconnected. Check the recording on the camera." : "Camera disconnected. Retrying…")
            : "A signed application update is available. Review it in Settings.";
        Intent intent = new Intent(ctx, OpenTransfers.class).putExtra("section", channel);
        int id = camera ? 50 : 51;
        manager.notify(id, builder.setContentText(message).setStyle(new Notification.BigTextStyle().bigText(message))
            .setSmallIcon(camera ? android.R.drawable.stat_notify_error : android.R.drawable.ic_popup_sync)
            .setContentIntent(PendingIntent.getActivity(ctx, -id, intent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE))
            .setAutoCancel(true).build());
        if (!camera) sent.edit().putString("update",build).apply();
    }

    private static final java.util.Map<String, Integer> active = new java.util.HashMap<>();

    static synchronized void progress(Context ctx, String device, int percent) {
        active.put(device, percent);
        int total = 0;
        for (int value : active.values()) total += value;
        Intent transfer = new Intent(ctx, Transfers.class)
            .putExtra("percent", total / active.size()).putExtra("cameras", active.size());
        try {
            if (Build.VERSION.SDK_INT >= 26) ctx.startForegroundService(transfer);
            else ctx.startService(transfer);
        } catch (RuntimeException error) {
            active.remove(device);
            throw error;
        }
    }

    static synchronized void finished(Context ctx, String outcome, String device) {
        active.remove(device);
        if (active.isEmpty()) ctx.stopService(new Intent(ctx, Transfers.class));
        if (Build.VERSION.SDK_INT >= 33 && ctx.checkSelfPermission("android.permission.POST_NOTIFICATIONS") != PackageManager.PERMISSION_GRANTED) return;
        if (outcome.equals("paused")) return;
        boolean failed = outcome.equals("failed");
        if (!failed && shooting) return;
        Notification.Builder builder = notification(ctx).setAutoCancel(true)
            .setSmallIcon(failed ? android.R.drawable.stat_notify_error : android.R.drawable.stat_sys_download_done)
            .setContentText(failed ? "Download interrupted. Review tasks." : "Download verified");
        if (failed && !device.isEmpty()) {
            builder.addAction(new Notification.Action.Builder(android.R.drawable.ic_popup_sync,
                "Retry", tasks(ctx, device)).build());
        }
        ctx.getSystemService(NotificationManager.class).notify(device, failed ? 49 : 48, builder.build());
    }

    @Override public int onStartCommand(Intent i, int flags, int startId) {
        int percent = i == null ? 0 : Math.max(0, Math.min(100, i.getIntExtra("percent", 0)));
        startForeground(47, notification(this).setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentText(i != null && i.getIntExtra("cameras", 1) > 1 ? "Downloading from two cameras" : "Downloading camera files").setOngoing(true)
            .setProgress(100, percent, percent == 0).build());
        return START_NOT_STICKY;
    }
    @Override public void onTimeout(int startId, int type) { stopSelf(); }
}
