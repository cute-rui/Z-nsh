package org.znsh.radio;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;

/** Only immutable notification intents can open this internal activity. */
public final class OpenTransfers extends Activity {
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        if (state == null) {
            String retry = getIntent().getStringExtra("retry");
            String section = getIntent().getStringExtra("section");
            CameraRadio.transferAction.set("camera".equals(section) ? ":camera" :
                "system".equals(section) ? ":system" : retry == null ? "open" : retry);
            Intent main = getPackageManager().getLaunchIntentForPackage(getPackageName());
            if (main != null) {
                main.addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
                startActivity(main);
            }
        }
        finish();
    }
}
