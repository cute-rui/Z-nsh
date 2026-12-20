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
        String[] requested = AccessPlan.permissions(purpose,sdk);
        ArrayList<String> missing = new ArrayList<>();
        for (String key : requested) {
            String permission = "android.permission." + key;
            if (checkSelfPermission(permission) != PackageManager.PERMISSION_GRANTED) missing.add(permission);
        }
        // On Android 12+ a request to upgrade from approximate to precise
        // must include both location permissions in the same prompt.
        if (sdk>=31 && missing.size()==1 && missing.get(0).endsWith(".ACCESS_FINE_LOCATION"))
            missing.add("android.permission.ACCESS_COARSE_LOCATION");
        if (missing.isEmpty()) finish();
        else requestPermissions(missing.toArray(new String[0]), 1);
    }

    @Override public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        finish();
    }
}
