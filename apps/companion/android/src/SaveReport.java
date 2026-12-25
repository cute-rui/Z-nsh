package org.znsh.radio;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.widget.Toast;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;

/** The user chooses a single new document. No storage permission is needed. */
public final class SaveReport extends Activity {
    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        if (saved != null) return;
        boolean csv = getIntent().getBooleanExtra("csv",false);
        Intent prompt = new Intent(Intent.ACTION_CREATE_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE).setType(csv ? "text/csv" : "application/json")
            .putExtra(Intent.EXTRA_TITLE, csv ? "znsh-transfers.csv" : getIntent().getBooleanExtra("settings",false)
                ? "znsh-settings.json" : "znsh-diagnostics.json");
        startActivityForResult(prompt, 1);
    }

    @Override public void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != 1 || result != RESULT_OK || data == null || data.getData() == null ||
            !"content".equals(data.getData().getScheme())) {
            finish();
            return;
        }
        new Thread(() -> {
            boolean saved = false;
            String json = getIntent().getStringExtra("report");
            try (OutputStream out = getContentResolver().openOutputStream(data.getData(), "w")) {
                if (out != null && json != null) {
                    out.write(json.getBytes(StandardCharsets.UTF_8));
                    out.flush();
                    saved = true;
                }
            } catch (Exception ignored) { saved = false; }
            final boolean success = saved;
            runOnUiThread(() -> {
                Toast.makeText(this, success ? "File saved" : "Could not save file", Toast.LENGTH_SHORT).show();
                finish();
            });
        }).start();
    }
}
