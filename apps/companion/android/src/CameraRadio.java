package org.znsh.radio;

import android.content.Context;
import android.content.Intent;
import android.net.*;
import android.net.nsd.*;
import android.net.wifi.WifiNetworkSpecifier;
import android.os.*;
import java.net.*;
import java.io.IOException;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;
import org.json.*;

public final class CameraRadio {
    static final java.util.concurrent.atomic.AtomicReference<String> transferAction =
        new java.util.concurrent.atomic.AtomicReference<>("");
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final Map<String, JSONObject> services = new ConcurrentHashMap<>();
    private static final BleDiscovery ble = new BleDiscovery();
    private static volatile Network requested;
    private static volatile ConnectivityManager.NetworkCallback callback;
    private static volatile String wifiStatus = "Use the current Wi-Fi network";
    private static volatile String discoveryStatus = "";
    private static NsdManager.DiscoveryListener discovery;

    // Never change the process default route. Both PTP channels use the selected Wi-Fi.
    private static int socket(ConnectivityManager manager, String host, int port) throws IOException {
        Network route = requested;
        if (route == null && callback != null) throw new IOException("Waiting for camera Wi-Fi");
        if (route == null) {
            Network active = manager.getActiveNetwork();
            NetworkCapabilities caps = manager.getNetworkCapabilities(active);
            if (caps != null && caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) route = active;
        }
        if (route == null) throw new IOException("Connect to camera Wi-Fi first");
        try (Socket s = route.getSocketFactory().createSocket()) {
            s.connect(new InetSocketAddress(InetAddress.getByName(host), port), 3000);
            // Duplicate before Java closes its socket. The Rust worker takes ownership.
            try (ParcelFileDescriptor pfd = ParcelFileDescriptor.fromSocket(s)) {
                return pfd.detachFd();
            }
        }
    }

    private static void release(ConnectivityManager manager) {
        ConnectivityManager.NetworkCallback previous = callback;
        callback = null;
        requested = null;
        if (previous != null) {
            try { manager.unregisterNetworkCallback(previous); } catch (IllegalArgumentException ignored) {}
        }
        wifiStatus = "Use the current Wi-Fi network";
    }

    private static void join(ConnectivityManager manager, String ssid, String pass) {
        if (Build.VERSION.SDK_INT < 29) {
            wifiStatus = "Choose the camera Wi-Fi in Android settings";
            return;
        }
        WifiNetworkSpecifier.Builder wifi = new WifiNetworkSpecifier.Builder().setSsid(ssid);
        if (!pass.isEmpty()) wifi.setWpa2Passphrase(pass);
        NetworkRequest request = new NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .setNetworkSpecifier(wifi.build()).build();
        release(manager);
        wifiStatus = "Approve camera Wi-Fi";
        callback = new ConnectivityManager.NetworkCallback() {
            @Override public void onAvailable(Network network) {
                if (callback != this) return;
                requested = network;
                wifiStatus = "Camera Wi-Fi connected";
            }
            @Override public void onUnavailable() {
                if (callback == this) wifiStatus = "Wi-Fi declined or timed out. Check the password and retry";
            }
            @Override public void onLost(Network network) {
                if (callback != this) return;
                requested = null;
                wifiStatus = "Camera Wi-Fi lost. Join again";
            }
        };
        manager.requestNetwork(request, callback, 30000);
    }

    private static synchronized void stop(NsdManager manager, NsdManager.DiscoveryListener session) {
        if (discovery != session || session == null) return;
        discovery = null;
        try { manager.stopServiceDiscovery(session); } catch (IllegalArgumentException ignored) {}
    }
    private static synchronized void discover(NsdManager manager) {
        stop(manager, discovery);
        services.clear();
        discoveryStatus = "Looking for PTP cameras";
        NsdManager.DiscoveryListener session = new NsdManager.DiscoveryListener() {
            final Queue<NsdServiceInfo> pending = new ArrayDeque<>();
            boolean busy;
            private synchronized void next() {
                if (busy || pending.isEmpty() || discovery != this) return;
                busy = true;
                manager.resolveService(pending.remove(), new NsdManager.ResolveListener() {
                    private void advance() {
                        synchronized (pending) { busy = false; }
                        next();
                    }
                    @Override public void onServiceResolved(NsdServiceInfo info) {
                        try {
                            if (info.getHost() != null) {
                                String host = info.getHost().getHostAddress();
                                services.put(host + "/" + info.getPort(), new JSONObject().put("host", host)
                                    .put("name", info.getServiceName()).put("port", info.getPort()));
                            }
                        } catch (JSONException ignored) {}
                        advance();
                    }
                    @Override public void onResolveFailed(NsdServiceInfo info, int code) { advance(); }
                });
            }
            @Override public void onDiscoveryStarted(String type) {}
            @Override public synchronized void onServiceFound(NsdServiceInfo info) {
                pending.add(info);
                next();
            }
            @Override public void onServiceLost(NsdServiceInfo info) {
                for (Map.Entry<String, JSONObject> entry : services.entrySet()) {
                    if (info.getServiceName().equals(entry.getValue().optString("name"))) services.remove(entry.getKey());
                }
            }
            @Override public void onDiscoveryStopped(String type) { discoveryStatus = "Discovery finished"; }
            @Override public void onStartDiscoveryFailed(String type, int code) { discoveryStatus = "Discovery failed. Enter the camera address"; }
            @Override public void onStopDiscoveryFailed(String type, int code) {}
        };
        discovery = session;
        manager.discoverServices("_ptp._tcp.", NsdManager.PROTOCOL_DNS_SD, session);
        MAIN.postDelayed(() -> stop(manager, session), 10000);
    }

    static native String readSymbol(int width, int height, byte[] bytes, boolean recovery);
    public static String scanSymbol(Context ctx,String action) { return CodeReader.request(ctx,action); }
    public static byte[] externalFrame(){return ExternalVideo.frame();}
    public static String command(Context context, String input) {
        try {
            JSONObject data = new JSONObject(input);
            if (data.has("language")) AppText.select(data.optString("language"));
            if (data.getString("operation").startsWith("usb")) return UsbHost.command(context, data);
            ConnectivityManager cm = context.getSystemService(ConnectivityManager.class);
            switch (data.getString("operation")) {
                case "installedProduct": {
                    android.content.pm.PackageInfo info = context.getPackageManager()
                        .getPackageInfo(context.getPackageName(), 0);
                    long build = Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode;
                    return new JSONObject().put("id", info.packageName).put("build", build).toString();
                }
                case "sessionHealth":return SessionHealth.read(context,data.getBoolean("enabled"),data.getBoolean("clear"));
                case "directAccess":
                    try {
                        DirectVideo.access(context, data.getString("id"));
                        return ExternalVideo.devices(context).toString();
                    } catch(Exception failure) {
                        return new JSONObject().put("error","Check camera and USB access, then refresh").toString();
                    }
                case "directOpen":
                    try { return DirectVideo.open(context, data.getString("id")); }
                    catch(Exception failure) { return new JSONObject().put("error","Check camera and USB access, then refresh").toString(); }
                case "directRunning":
                    return new JSONObject().put("running", DirectVideo.streaming(data.getLong("ticket"))).toString();
                case "directStop":
                    DirectVideo.stop(data.getLong("ticket"));
                    return "{}";
                case "externalList":return ExternalVideo.devices(context).toString();
                case "externalStart":
                    try { ExternalVideo.start(context,data.getString("id"),data.getInt("edge"));return "{}"; }
                    catch(Exception e){return "{\"error\":\"External camera unavailable. Check permission and USB video support.\"}";}
                case "externalStop": ExternalVideo.stop(); return "{}";
                case "conditions": {
                    BatteryManager battery = context.getSystemService(BatteryManager.class);
                    PowerManager heat = context.getSystemService(PowerManager.class);
                    int level = battery == null ? -1 : battery.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY);
                    int thermal = Build.VERSION.SDK_INT >= 29 && heat != null ? heat.getCurrentThermalStatus() : 0;
                    return new JSONObject().put("battery",level).put("thermal",thermal).toString();
                }
                case "recordMemo": MemoCapture.launch(context,data);return "{}";
                case "releaseMemo": MemoCapture.release(data.getString("id"));return "{}";
                case "pickMedia": ImportMedia.open(context,data.optBoolean("photos"));return "{}";
                case "releaseMedia": ImportMedia.release(data.getString("id"));return "{}";
                case "decodeStill": return StillDecoder.decode(context,data);
                case "clock": return PhoneContext.clock(data.optBoolean("zoned")).toString();
                case "locate": return PhoneContext.locate(context,data.getLong("fixId"));
                case "installRelease": return ReleaseInstaller.request(context, data);
                case "socket": return new JSONObject().put("fd", socket(cm, data.getString("host"), data.getInt("port"))).toString();
                case "permissions":
                    context.startActivity(new Intent(context, RequestAccess.class)
                        .putExtra("purpose", data.getString("purpose")).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                    break;
                case "keepMedia":
                    if(Build.VERSION.SDK_INT<26)return new JSONObject().put("error","Requires Android 8 or later").toString();
                    context.startActivity(new Intent(context,KeepMedia.class)
                        .putExtra("root",data.getString("root")).putExtra("language",data.optString("language"))
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                    return "{}";
                case "cameraStore":return CameraStore.command(context,data);
                case "intervalService":return IntervalShooting.command(context,data);
                case "powerSettings":
                    context.startActivity(new Intent(android.provider.Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                    return "{}";
                case "storageSettings":
                    context.startActivity(new Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                        android.net.Uri.fromParts("package",context.getPackageName(),null)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                    return "{}";
                case "report":
                    String report = data.getString("report");
                    if (report.length() > 128000) throw new IllegalArgumentException();
                    context.startActivity(new Intent(context, SaveReport.class).putExtra("report", report)
                        .putExtra("settings",data.optBoolean("settings")).putExtra("csv",data.optBoolean("csv"))
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                    return "{}";
                case "join": join(cm, data.getString("ssid"), data.optString("password")); break;
                case "release": release(cm); break;
                case "discover": discover(context.getSystemService(NsdManager.class)); break;
                case "scan": ble.scan(context); break;
                case "identify": ble.identify(context, data.getString("address")); break;
                case "notice":
                    Transfers.notice(context, data.optString("build"), data.optBoolean("unknown"));
                    return "{}";
                case "shooting":
                    Transfers.shooting = data.getBoolean("active");
                    return "{}";
                case "transfer":
                    Transfers.progress(context, data.getString("device"), data.optInt("percent"));
                    return "{}";
                case "finished":
                    Transfers.finished(context, data.optString("outcome"), data.optString("device"));
                    return "{}";
                case "network":
                case "updates":
                    Network route = requested;
                    if (route == null && callback == null) route = cm.getActiveNetwork();
                    NetworkCapabilities caps = route == null ? null : cm.getNetworkCapabilities(route);
                    boolean ready = caps != null && caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI);
                    if (data.getString("operation").equals("network")) return new JSONObject().put("wifi", ready).toString();
                    PowerManager power=context.getSystemService(PowerManager.class);
                    int rssi=caps!=null && Build.VERSION.SDK_INT>=29 ? caps.getSignalStrength() : 0;
                    return new JSONObject().put("interactive",power==null || power.isInteractive())
                        .put("rssi",ready && rssi>=-127 && rssi<0 ? rssi : 0).put("location",PhoneContext.take())
                        .put("network", ready ? Long.toString(route.getNetworkHandle()) : "")
                        .put("importBatch",ImportMedia.status())
                        .put("voice",MemoCapture.status())
                        .put("task", transferAction.getAndSet("")).toString();
                case "status": break;
                default: return "{\"error\":\"Unknown Android action\"}";
            }
            return new JSONObject().put("wifi", wifiStatus).put("discovery", discoveryStatus)
                .put("services", new JSONArray(services.values())).put("ble", ble.snapshot()).toString();
        } catch (SecurityException e) {
            return "{\"error\":\"Check nearby device permissions. You can still enter a Wi-Fi address.\"}";
        } catch (IOException e) {
            return "{\"error\":\"Camera unavailable. Check camera Wi-Fi, address and pairing.\"}";
        } catch (Exception e) {
            return "{\"error\":\"Android could not complete the request. Check permissions and retry.\"}";
        }
    }
}
