package org.znsh.radio;

import android.bluetooth.*;
import android.bluetooth.le.*;
import android.content.Context;
import android.os.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import org.json.*;

final class BleDiscovery {
    private static final UUID CONFIG = UUID.fromString("0000de00-3dd4-4255-8d62-6dc7b9bd5561");
    private static final UUID INFO = assigned(0x180a);
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private final Map<String, BluetoothDevice> nearby = new LinkedHashMap<>();
    private final Map<String, JSONObject> cards = new LinkedHashMap<>();
    private ScanCallback session;
    private BluetoothGatt current;
    private String status = "";

    private static UUID assigned(int id) {
        return UUID.fromString(String.format(Locale.ROOT, "0000%04x-0000-1000-8000-00805f9b34fb", id));
    }
    synchronized JSONObject snapshot() throws JSONException {
        return new JSONObject().put("status", status).put("devices", new JSONArray(cards.values()));
    }
    synchronized void scan(Context context) {
        BluetoothAdapter adapter = context.getSystemService(BluetoothManager.class).getAdapter();
        if (adapter == null || !adapter.isEnabled()) {
            status = "Turn on Bluetooth and retry.";
            return;
        }
        BluetoothLeScanner scanner = adapter.getBluetoothLeScanner();
        if (scanner == null) { status = "Bluetooth scanner unavailable"; return; }
        if (session != null) scanner.stopScan(session);
        nearby.clear();
        cards.clear();
        status = "Looking for nearby cameras";
        ScanCallback callback = new ScanCallback() {
            @Override public void onScanResult(int type, ScanResult result) {
                synchronized (BleDiscovery.this) {
                    if (this != session) return;
                    BluetoothDevice device = result.getDevice();
                    String address = device.getAddress();
                    if (nearby.containsKey(address) || nearby.size() >= 64) return;
                    nearby.put(address, device);
                    try {
                        String name = result.getScanRecord() == null ? null : result.getScanRecord().getDeviceName();
                        cards.put(address, new JSONObject().put("address", address).put("rssi", result.getRssi())
                            .put("name", name == null ? "Camera" : name));
                    } catch (JSONException ignored) {}
                }
            }
            @Override public void onScanFailed(int code) {
                synchronized (BleDiscovery.this) {
                    if (session == this) { session = null; status = "Bluetooth scan failed. Retry shortly."; }
                }
            }
        };
        session = callback;
        scanner.startScan(Collections.singletonList(new ScanFilter.Builder().setServiceUuid(new ParcelUuid(CONFIG)).build()),
            new ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build(), callback);
        MAIN.postDelayed(() -> {
            synchronized (BleDiscovery.this) {
                if (callback != session) return;
                session = null;
                try { scanner.stopScan(callback); } catch (RuntimeException ignored) {}
                status = cards.isEmpty() ? "No camera found. Check pairing mode and location." : "Scan finished";
            }
        }, 10000);
    }

    private synchronized void finish(BluetoothGatt gatt, String result) {
        if (current == null || gatt != current) return;
        current = null;
        status = result;
        try { gatt.close(); } catch (SecurityException ignored) {}
    }
    synchronized void identify(Context context, String address) {
        BluetoothDevice device = nearby.get(address);
        if (device == null) { status = "Scan again to find this camera"; return; }
        if (current != null) finish(current, "");
        status = "Reading device information";
        current = device.connectGatt(context, false, new BluetoothGattCallback() {
            final int[] fields = {0x2a29, 0x2a24, 0x2a25, 0x2a26};
            final String[] keys = {"make", "model", "serial", "firmware"};
            int next;
            @Override public void onConnectionStateChange(BluetoothGatt g, int code, int state) {
                synchronized (BleDiscovery.this) {
                    if (g != current) return;
                    try {
                        if (code != BluetoothGatt.GATT_SUCCESS || state != BluetoothProfile.STATE_CONNECTED || !g.discoverServices())
                            finish(g, "Camera busy or unavailable. Try again.");
                    } catch (SecurityException e) { finish(g, "Bluetooth access needed"); }
                }
            }
            @Override public void onServicesDiscovered(BluetoothGatt g, int code) {
                synchronized (BleDiscovery.this) {
                    if (g != current) return;
                    if (code != BluetoothGatt.GATT_SUCCESS || g.getService(INFO) == null || g.getService(CONFIG) == null)
                        finish(g, "Required camera services unavailable");
                    else readNext(g);
                }
            }
            private void readNext(BluetoothGatt g) {
                try {
                    while (next < fields.length) {
                        BluetoothGattCharacteristic c = g.getService(INFO).getCharacteristic(assigned(fields[next]));
                        if (c != null && g.readCharacteristic(c)) return;
                        next++;
                    }
                    finish(g, "Device information read. Select camera Wi-Fi to connect.");
                } catch (SecurityException e) { finish(g, "Bluetooth access needed"); }
            }
            @Override public void onCharacteristicRead(BluetoothGatt g, BluetoothGattCharacteristic c, int code) {
                synchronized (BleDiscovery.this) {
                    if (g != current || next >= fields.length || !assigned(fields[next]).equals(c.getUuid())) return;
                    JSONObject card = cards.get(address);
                    if (card != null && code == BluetoothGatt.GATT_SUCCESS && c.getValue() != null) {
                        try { card.put(keys[next], new String(c.getValue(), StandardCharsets.UTF_8).trim()); }
                        catch (JSONException ignored) {}
                    }
                    next++;
                    readNext(g);
                }
            }
        }, BluetoothDevice.TRANSPORT_LE);
        BluetoothGatt opened = current;
        MAIN.postDelayed(() -> finish(opened, "Camera timed out. Move closer and retry."), 10000);
    }
}
