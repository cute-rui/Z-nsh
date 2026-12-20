package org.znsh.radio;

import android.app.Activity;
import android.os.Build;
import android.os.Bundle;
import android.content.pm.PackageManager;
import java.util.ArrayList;

public final class RequestAccess extends Activity {
    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        if (saved != null) return;
        int sdk = Build.VERSION.SDK_INT;
        String purpose = getIntent().getStringExtra("purpose");
        ArrayList<String> requested = new ArrayList<>();
        if ("external".equals(purpose)) {
            requested.add("CAMERA");
        } else if ("notifications".equals(purpose)) {
            if (sdk >= 33) requested.add("POST_NOTIFICATIONS");
        } else if ("wifi".equals(purpose) && sdk >= 33) {
            requested.add("NEARBY_WIFI_DEVICES");
        } else {
            if ("ble".equals(purpose) && sdk >= 31) {
                requested.add("BLUETOOTH_SCAN");
                requested.add("BLUETOOTH_CONNECT");
            }
            requested.add("ACCESS_COARSE_LOCATION");
            requested.add("ACCESS_FINE_LOCATION");
        }
        ArrayList<String> missing = new ArrayList<>();
        for (String key : requested) {
            String permission = "android.permission." + key;
            if (checkSelfPermission(permission) != PackageManager.PERMISSION_GRANTED) missing.add(permission);
        }
        if (missing.isEmpty()) finish();
        else requestPermissions(missing.toArray(new String[0]), 1);
    }

    @Override public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        finish();
    }
}
