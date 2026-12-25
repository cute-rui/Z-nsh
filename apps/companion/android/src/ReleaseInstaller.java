package org.znsh.radio;

import android.app.Activity;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.widget.Toast;
import java.io.File;
import java.io.FileInputStream;
import java.io.OutputStream;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.HashSet;
import org.json.JSONObject;

/** A signed catalog can offer an APK. Only the system installer can apply it. */
public final class ReleaseInstaller extends Activity {
    private static void checkContents(File apk, String expected, OutputStream destination) throws Exception {
        MessageDigest hash = MessageDigest.getInstance("SHA-256");
        try (FileInputStream in = new FileInputStream(apk)) {
            byte[] buffer = new byte[65536];
            int n;
            while ((n = in.read(buffer)) != -1) {
                hash.update(buffer, 0, n);
                if (destination != null) destination.write(buffer, 0, n);
            }
        }
        StringBuilder hex = new StringBuilder();
        for (byte b : hash.digest()) hex.append(String.format(java.util.Locale.ROOT, "%02x", b & 255));
        if (!expected.contentEquals(hex)) throw new SecurityException();
    }

    // Validate before opening Settings. This path never prompts or starts a session.
    static File verify(Context context, JSONObject request) throws Exception {
        if (Build.VERSION.SDK_INT < 28) throw new SecurityException();
        File apk = new File(request.getString("path")).getCanonicalFile();
        String expected = request.getString("digest");
        if (!apk.toPath().startsWith(context.getDataDir().getCanonicalFile().toPath()) ||
            !"signed-updates".equals(apk.getParentFile().getName()) ||
            !expected.matches("[a-f0-9]{64}") || !apk.getName().equals(expected+".apk")) {
            throw new SecurityException();
        }
        checkContents(apk, expected, null);
        PackageManager manager = context.getPackageManager();
        PackageInfo installed = manager.getPackageInfo(context.getPackageName(), PackageManager.GET_SIGNING_CERTIFICATES);
        PackageInfo update = manager.getPackageArchiveInfo(apk.getPath(), PackageManager.GET_SIGNING_CERTIFICATES);
        if (update == null || !installed.packageName.equals(update.packageName) ||
            update.getLongVersionCode() != request.getLong("build") ||
            update.getLongVersionCode() <= installed.getLongVersionCode() ||
            installed.signingInfo == null || update.signingInfo == null) throw new SecurityException();
        Signature[] before = installed.signingInfo.getApkContentsSigners();
        Signature[] after = update.signingInfo.getApkContentsSigners();
        if (before == null || before.length == 0 || after == null || before.length != after.length ||
            !new HashSet<>(Arrays.asList(before)).equals(new HashSet<>(Arrays.asList(after)))) {
            throw new SecurityException();
        }
        return apk;
    }

    static String request(Context context, JSONObject request) throws Exception {
        File apk = verify(context, request);
        PackageManager manager = context.getPackageManager();
        if (!manager.canRequestPackageInstalls()) {
            Intent settings = new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:"+context.getPackageName())).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            context.startActivity(settings);
            return new JSONObject().put("message","Review installation access, then tap Install again.").toString();
        }
        PackageInstaller installer = manager.getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(context.getPackageName());
        params.setSize(apk.length());
        if (Build.VERSION.SDK_INT >= 31) {
            params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED);
        }
        int id = installer.createSession(params);
        boolean submitted = false;
        try (PackageInstaller.Session session = installer.openSession(id)) {
            try (OutputStream out = session.openWrite("base.apk", 0, apk.length())) {
                // Recheck the exact bytes given to the system even if the file was replaced.
                checkContents(apk, request.getString("digest"), out);
                session.fsync(out);
            }
            Intent callback = new Intent(context, ReleaseInstaller.class).setAction("org.znsh.radio.UPDATE_STATUS");
            int flags = PendingIntent.FLAG_UPDATE_CURRENT;
            if (Build.VERSION.SDK_INT >= 31) flags |= PendingIntent.FLAG_MUTABLE;
            session.commit(PendingIntent.getActivity(context,id,callback,flags).getIntentSender());
            submitted = true;
        } finally {
            if (!submitted) installer.abandonSession(id);
        }
        return new JSONObject().put("message","Confirm the update in Android.").toString();
    }

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        Intent result = getIntent();
        if (state == null && "org.znsh.radio.UPDATE_STATUS".equals(result.getAction())) {
            int code = result.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
            if (code == PackageInstaller.STATUS_PENDING_USER_ACTION) {
                Intent confirm = result.getParcelableExtra(Intent.EXTRA_INTENT);
                if (confirm != null) startActivity(confirm);
            } else {
                Toast.makeText(this, code == PackageInstaller.STATUS_SUCCESS ? "Installed" : "Update not installed",
                    Toast.LENGTH_LONG).show();
            }
        }
        finish();
    }
}
