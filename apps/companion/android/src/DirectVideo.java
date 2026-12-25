package org.znsh.radio;

import android.Manifest;
import android.app.*;
import android.content.Context;
import android.content.pm.PackageManager;
import android.hardware.usb.*;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.util.Base64;
import java.io.IOException;
import org.json.JSONArray;
import org.json.JSONObject;

/** Only an explicitly selected USB VideoStreaming interface may reach libusb. */
final class DirectVideo implements Application.ActivityLifecycleCallbacks {
    private static DirectVideo active;
    private static long sequence;
    private final long ticket;
    private final Application app;
    private final String key;
    private final UsbManager manager;
    private final UsbDevice device;

    private DirectVideo(Context context, UsbManager manager, UsbDevice device) {
        this.app = (Application) context.getApplicationContext();
        this.manager = manager;
        this.device = device;
        this.key = id(device);
        ticket = ++sequence;
        app.registerActivityLifecycleCallbacks(this);
    }

    private static boolean video(UsbDevice d) {
        for (int i = 0; i < d.getInterfaceCount(); i++) {
            UsbInterface face = d.getInterface(i);
            if (face.getInterfaceClass() == UsbConstants.USB_CLASS_VIDEO &&
                face.getInterfaceSubclass() == 2) return true;
        }
        return false;
    }

    private static String id(UsbDevice d) {
        return "uvc:" + d.getDeviceId() + ":" + d.getVendorId() + ":" + d.getProductId();
    }

    private static boolean allowed(Context c) {
        return c.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED;
    }

    static JSONArray list(Context c) throws Exception {
        JSONArray result = new JSONArray();
        UsbManager manager = c.getSystemService(UsbManager.class);
        if (manager != null && allowed(c)) {
            for (UsbDevice d : manager.getDeviceList().values()) {
                if (!video(d)) continue;
                String name = d.getProductName();
                result.put(new JSONObject().put("id", id(d))
                    .put("name", (name == null ? "USB" : name) + " · " + d.getDeviceId())
                    .put("allowed", manager.hasPermission(d)));
            }
        }
        return result;
    }

    private static UsbDevice find(Context c, UsbManager manager, String key) throws IOException {
        if (!allowed(c)) throw new SecurityException();
        if (manager != null) for (UsbDevice d : manager.getDeviceList().values())
            if (video(d) && id(d).equals(key)) return d;
        throw new IOException("USB video unavailable");
    }

    static void access(Context c, String key) throws Exception {
        UsbManager manager = c.getSystemService(UsbManager.class);
        UsbDevice device = find(c, manager, key);
        if (!manager.hasPermission(device)) UsbHost.request(c, manager, device, true);
    }

    // The worker owns one duplicated file descriptor. Keep the permission
    // check and the selection in Java, including after an activity pause.
    static synchronized String open(Context c, String key) throws Exception {
        UsbManager manager = c.getSystemService(UsbManager.class);
        UsbDevice d = find(c, manager, key);
        if (!manager.hasPermission(d) || active != null) throw new SecurityException();
        ActivityManager.RunningAppProcessInfo info = new ActivityManager.RunningAppProcessInfo();
        ActivityManager.getMyMemoryState(info);
        if (info.importance > ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND)
            throw new SecurityException();
        UsbDeviceConnection connection = manager.openDevice(d);
        if (connection == null) throw new IOException("USB video unavailable");
        try {
            byte[] descriptors = connection.getRawDescriptors();
            if (descriptors == null || descriptors.length == 0 || descriptors.length > 262144)
                throw new IOException("Missing USB video configuration");
            try (ParcelFileDescriptor file = ParcelFileDescriptor.fromFd(connection.getFileDescriptor())) {
                DirectVideo created = new DirectVideo(c, manager, d);
                active = created;
                try {
                    String result = new JSONObject().put("ticket", created.ticket)
                        .put("descriptors", Base64.encodeToString(descriptors, Base64.NO_WRAP))
                        .put("fd", file.getFd()).toString();
                    file.detachFd();
                    return result;
                } catch (Exception failure) {
                    stop(created.ticket);
                    throw failure;
                }
            }
        } finally {
            connection.close();
        }
    }

    static synchronized boolean streaming(long ticket) {
        if (active == null || active.ticket != ticket || !allowed(active.app)) return false;
        UsbDevice current = active.manager.getDeviceList().get(active.device.getDeviceName());
        return current != null && active.key.equals(id(current)) && active.manager.hasPermission(current);
    }

    static synchronized void stop(long ticket) {
        if (active == null || active.ticket != ticket) return;
        active.app.unregisterActivityLifecycleCallbacks(active);
        active = null;
    }

    @Override public void onActivityPaused(Activity a) { stop(ticket); }
    @Override public void onActivityCreated(Activity a, Bundle b) {}
    @Override public void onActivityStarted(Activity a) {}
    @Override public void onActivityResumed(Activity a) {}
    @Override public void onActivityStopped(Activity a) {}
    @Override public void onActivityDestroyed(Activity a) {}
    @Override public void onActivitySaveInstanceState(Activity a, Bundle b) {}
}
