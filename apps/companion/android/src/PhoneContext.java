package org.znsh.radio;

import android.content.Context;
import android.content.pm.PackageManager;
import android.location.Location;
import android.location.LocationManager;
import android.location.LocationListener;
import android.os.*;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicReference;
import org.json.JSONObject;
import org.json.JSONException;

final class PhoneContext {
    private static final Handler main = new Handler(Looper.getMainLooper());
    private static final AtomicReference<JSONObject> fix = new AtomicReference<>();
    private static long active;

    static JSONObject clock(boolean zoned) throws JSONException {
        SimpleDateFormat format = new SimpleDateFormat(zoned ? "yyyyMMdd'T'HHmmssZ" : "yyyyMMdd'T'HHmmss",Locale.ROOT);
        long now=System.currentTimeMillis();
        return new JSONObject().put("now",format.format(new Date(now))).put("next",format.format(new Date(now+1000)));
    }

    static JSONObject take() { return fix.getAndSet(null); }

    private static synchronized void finish(long id, Location location) {
        if (active!=id) return;
        active=0;
        try {
            JSONObject value=new JSONObject().put("id",id);
            long age=location==null ? Long.MAX_VALUE :
                (SystemClock.elapsedRealtimeNanos()-location.getElapsedRealtimeNanos())/1000000L;
            if (location==null || age<0 || age>60000 || !location.hasAccuracy() ||
                !Double.isFinite(location.getLatitude()) || !Double.isFinite(location.getLongitude())) {
                value.put("message","No recent location. Check phone location settings.");
            } else {
                value.put("lat",Math.round(location.getLatitude()*1000000))
                    .put("lon",Math.round(location.getLongitude()*1000000))
                    .put("meters",Math.ceil(location.getAccuracy()));
            }
            fix.set(value);
        } catch (JSONException ignored) {}
    }

    static synchronized String locate(Context context,long id) throws JSONException {
        if (id<=0) throw new IllegalArgumentException();
        boolean fine=context.checkSelfPermission("android.permission.ACCESS_FINE_LOCATION")==PackageManager.PERMISSION_GRANTED;
        boolean coarse=context.checkSelfPermission("android.permission.ACCESS_COARSE_LOCATION")==PackageManager.PERMISSION_GRANTED;
        JSONObject result=new JSONObject().put("id",id);
        if (!fine && !coarse) {
            return result.put("message","Allow phone location first. You can still read photo metadata.").toString();
        }
        LocationManager manager=context.getSystemService(LocationManager.class);
        if (manager==null) return result.put("message","Phone location unavailable").toString();
        String provider=manager.isProviderEnabled(LocationManager.NETWORK_PROVIDER)? LocationManager.NETWORK_PROVIDER :
            fine && manager.isProviderEnabled(LocationManager.GPS_PROVIDER) ? LocationManager.GPS_PROVIDER : null;
        if (provider==null) return result.put("message","Phone location unavailable").toString();
        active=id;
        fix.set(null);
        try {
            if (Build.VERSION.SDK_INT>=30) {
                CancellationSignal cancel=new CancellationSignal();
                manager.getCurrentLocation(provider,cancel,context.getMainExecutor(),location->finish(id,location));
                main.postDelayed(()->{cancel.cancel();finish(id,null);},20000);
            } else {
                LocationListener listener=new LocationListener(){
                    @Override public void onLocationChanged(Location location) {finish(id,location);}
                    @Override public void onProviderDisabled(String p) {finish(id,null);}
                    @Override public void onProviderEnabled(String p) {}
                    @Override public void onStatusChanged(String p,int s,Bundle b) {}
                };
                manager.requestSingleUpdate(provider,listener,Looper.getMainLooper());
                main.postDelayed(()->{manager.removeUpdates(listener);finish(id,null);},20000);
            }
        } catch (RuntimeException denied) {
            active=0;
            return result.put("message","Phone location unavailable").toString();
        }
        return result.put("message","Finding location…").toString();
    }
}
