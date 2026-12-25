package org.znsh.radio;

import android.app.PendingIntent;
import android.content.*;
import android.hardware.usb.*;
import android.os.Build;
import android.util.Base64;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.Arrays;
import java.util.concurrent.TimeoutException;
import org.json.*;

public final class UsbHost extends BroadcastReceiver {
    private static volatile String status = "";
    private static volatile String videoStatus = "";
    private static final int BLOCK = 16384;
    private static UsbDeviceConnection connection;
    private static UsbInterface claimed;
    private static UsbEndpoint in, out;
    private static UsbRequest interrupt;
    private static final ByteBuffer event = ByteBuffer.allocateDirect(64);

    @Override public void onReceive(Context context, Intent intent) {
        if (!"org.znsh.radio.USB_ACCESS".equals(intent.getAction())) return;
        int id = intent.getIntExtra("device", -1);
        UsbManager manager = context.getSystemService(UsbManager.class);
        boolean video = intent.getBooleanExtra("video", false);
        if (manager == null) return;
        for (UsbDevice device : manager.getDeviceList().values()) {
            if (device.getDeviceId() == id) {
                String message = manager.hasPermission(device)
                    ? "USB permission granted" : "USB permission denied. Allow access to retry.";
                if (video) videoStatus = message; else status = message;
                break;
            }
        }
    }

    static String videoStatus() {
        String message = videoStatus;
        videoStatus = "";
        return message;
    }

    static void request(Context context, UsbManager manager, UsbDevice device, boolean video) {
        Intent intent = new Intent(context, UsbHost.class).setAction("org.znsh.radio.USB_ACCESS")
            .putExtra("device", device.getDeviceId()).putExtra("video", video);
        PendingIntent answer = PendingIntent.getBroadcast(context, device.getDeviceId(), intent,
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        String message = "Check USB access, then refresh";
        if (video) videoStatus = message; else status = message;
        manager.requestPermission(device, answer);
    }

    private static UsbInterface ptp(UsbDevice device) {
        for (int i=0;i<device.getInterfaceCount();i++) {
            UsbInterface face = device.getInterface(i);
            if (face.getInterfaceClass()==UsbConstants.USB_CLASS_STILL_IMAGE &&
                face.getInterfaceSubclass()==1 && face.getInterfaceProtocol()==1) return face;
        }
        return null;
    }

    private static void close() {
        if (interrupt != null) {
            interrupt.cancel();
            interrupt.close();
            interrupt = null;
        }
        if (connection != null) {
            if (claimed!=null) connection.releaseInterface(claimed);
            connection.close();
        }
        connection=null;
        claimed=null;
        in=out=null;
    }

    private static void open(UsbManager manager, UsbDevice device) throws IOException {
        close();
        if (!manager.hasPermission(device)) throw new SecurityException();
        UsbInterface face=ptp(device);
        if (face==null) throw new IOException();
        UsbEndpoint events=null;
        for (int i=0;i<face.getEndpointCount();i++) {
            UsbEndpoint endpoint=face.getEndpoint(i);
            if (endpoint.getType()==UsbConstants.USB_ENDPOINT_XFER_BULK) {
                if (endpoint.getDirection()==UsbConstants.USB_DIR_IN) in=endpoint;
                else out=endpoint;
            } else if (endpoint.getType()==UsbConstants.USB_ENDPOINT_XFER_INT &&
                       endpoint.getDirection()==UsbConstants.USB_DIR_IN) events=endpoint;
        }
        if (in==null || out==null) throw new IOException();
        connection=manager.openDevice(device);
        if (connection==null || !connection.claimInterface(face,false)) throw new IOException();
        claimed=face;
        if (events!=null && Build.VERSION.SDK_INT>=26) {
            interrupt=new UsbRequest();
            if (!interrupt.initialize(connection,events)) throw new IOException();
            event.clear();
            if (!interrupt.queue(event)) throw new IOException();
        }
    }

    static synchronized String command(Context context, JSONObject input) throws JSONException {
        String op=input.getString("operation");
        UsbManager manager=context.getSystemService(UsbManager.class);
        if (manager==null && op.equals("usbList")) {
            return new JSONObject().put("devices",new JSONArray()).put("status","USB host unavailable").toString();
        }
        if (manager==null) return new JSONObject().put("error","USB host unavailable").toString();
        try {
            if (op.equals("usbClose")) {close();return "{}";}
            if (op.equals("usbRead") || op.equals("usbWrite") || op.equals("usbEvent")) {
                if (connection==null) throw new IOException();
                if (op.equals("usbWrite")) {
                    byte[] data=Base64.decode(input.getString("bytes"),Base64.NO_WRAP);
                    if (data.length>BLOCK || connection.bulkTransfer(out,data,data.length,5000)!=data.length) throw new IOException();
                    return "{}";
                }
                byte[] data;
                if (op.equals("usbRead")) {
                    data=new byte[BLOCK];
                    int n=connection.bulkTransfer(in,data,BLOCK,8000);
                    if (n<0) throw new IOException();
                    data=Arrays.copyOf(data,n);
                } else {
                    if (interrupt==null || Build.VERSION.SDK_INT<26) {
                        if (connection.getFileDescriptor()<0) throw new IOException();
                        return "{}";
                    }
                    try {
                        if (connection.requestWait(1)!=interrupt) throw new IOException();
                    } catch (TimeoutException timeout) {return "{}";}
                    data=new byte[event.position()];
                    event.flip();
                    event.get(data);
                    event.clear();
                    if (!interrupt.queue(event)) throw new IOException();
                }
                return new JSONObject().put("bytes",Base64.encodeToString(data,Base64.NO_WRAP)).toString();
            }
            JSONArray devices=new JSONArray();
            UsbDevice selected=null;
            for (UsbDevice dev:manager.getDeviceList().values()) {
                if (ptp(dev)==null) continue;
                if (dev.getDeviceId()==input.optInt("device",-1)) selected=dev;
                devices.put(new JSONObject().put("device",dev.getDeviceId()).put("name",dev.getProductName())
                    .put("vendor",dev.getVendorId()).put("product",dev.getProductId()).put("allowed",manager.hasPermission(dev)));
            }
            if (op.equals("usbList")) {
                String message=devices.length()==0 ? "" : status;
                status="";
                return new JSONObject().put("devices",devices).put("status",message).toString();
            }
            if (selected==null) throw new IOException();
            if (op.equals("usbAccess")) {
                request(context,manager,selected,false);
                return new JSONObject().put("devices",devices).put("status",status).toString();
            }
            if (!op.equals("usbOpen")) throw new IOException();
            open(manager,selected);
            return "{}";
        } catch (SecurityException e) {
            close();
            return new JSONObject().put("error","Grant access to the selected USB camera first").toString();
        } catch (Exception e) {
            close();
            return new JSONObject().put("error","USB camera unavailable. Reconnect the cable and close other camera apps.").toString();
        }
    }
}
