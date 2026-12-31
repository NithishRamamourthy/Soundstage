package io.soundstage.probe;

import android.Manifest;
import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import android.view.View;
import android.view.WindowInsets;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Switch;
import android.widget.TextView;
import java.util.Locale;

public class MainActivity extends Activity {
    private final Handler main = new Handler(Looper.getMainLooper());
    private Button power, recentre, noise;
    private TextView status, output;
    private ScrollView scroll;
    private Switch hold;
    private String shown = "";
    private boolean testing;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        page.setOnApplyWindowInsetsListener((v, insets) -> {
            android.graphics.Insets i = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            v.setPadding(i.left + 40, i.top + 24, i.right + 40, i.bottom + 24);
            return insets;
        });
        status = new TextView(this);
        status.setTextSize(20);
        status.setMaxLines(4); // the buttons must stay in view
        page.addView(status);
        power = button(page, "", v -> {
            if (SoundService.running) startService(new Intent(this, SoundService.class).setAction(SoundService.STOP));
            else if (allowed()) startForegroundService(new Intent(this, SoundService.class));
        });
        recentre = button(page, "Recentre (look straight ahead)", v -> startService(new Intent(this, SoundService.class).setAction(SoundService.RECENTRE)));
        Switch swap = new Switch(this);
        swap.setText("Swap direction (if the sound turns the wrong way)");
        swap.setPadding(16, 24, 16, 24);
        swap.setChecked(getPreferences(MODE_PRIVATE).getBoolean("swap2", false));
        SoundService.swapped = swap.isChecked();
        swap.setOnCheckedChangeListener((b, on) -> {
            SoundService.swapped = on;
            getPreferences(MODE_PRIVATE).edit().putBoolean("swap2", on).apply();
        });
        page.addView(swap);
        Switch compare = new Switch(this);
        compare.setText("Original sound (to compare)");
        compare.setPadding(16, 24, 16, 24);
        compare.setChecked(SoundService.original);
        compare.setOnCheckedChangeListener((b, on) -> SoundService.original = on);
        page.addView(compare);
        Switch hold = new Switch(this);
        hold.setText("Hold Bluetooth at 660 kbps (off if the sound stutters)");
        hold.setPadding(16, 24, 16, 24);
        hold.setChecked(SoundService.hold = getPreferences(MODE_PRIVATE).getBoolean("hold", true));
        hold.setEnabled(!SoundService.running);
        hold.setOnCheckedChangeListener((b, on) -> {
            SoundService.hold = on;
            getPreferences(MODE_PRIVATE).edit().putBoolean("hold", on).apply();
        });
        page.addView(this.hold = hold);
        noise = button(page, "Test noise cancelling (10 seconds)", v -> testNoise());
        button(page, "Copy the log", v -> getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("Soundstage log", SoundService.logText())));
        output = new TextView(this);
        output.setTextIsSelectable(true);
        scroll = new ScrollView(this);
        scroll.addView(output);
        page.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));
        setContentView(page);
        SoundService.openLog(this);
        if (state == null) {
            SoundService.log(Build.MODEL + ", Android " + Build.VERSION.RELEASE + " (API " + Build.VERSION.SDK_INT + "), " + SoundService.VERSION);
            SoundService.log("Start Shizuku, connect and wear the headphones, then press Start.");
        }
        allowed();
    }

    /** True when the Nearby devices permission is there; otherwise asks for what is missing. */
    private boolean allowed() {
        String[] wanted = {Manifest.permission.BLUETOOTH_CONNECT, Manifest.permission.POST_NOTIFICATIONS};
        for (String p : wanted) {
            if (checkSelfPermission(p) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(wanted, 1); // refusing notifications only hides the Stop button there
                break;
            }
        }
        return checkSelfPermission(wanted[0]) == PackageManager.PERMISSION_GRANTED;
    }

    private Button button(LinearLayout page, String label, View.OnClickListener click) {
        Button b = new Button(this);
        b.setText(label);
        b.setAllCaps(false);
        b.setOnClickListener(click);
        page.addView(b);
        return b;
    }

    @Override protected void onResume() { super.onResume(); refresh(); }

    @Override protected void onPause() { main.removeCallbacksAndMessages(null); super.onPause(); }

    private void refresh() {
        boolean on = SoundService.running;
        status.setText(SoundService.status + (on && SoundService.status.contains("times a second") ? String.format(Locale.ROOT, "\nHead turned %.0f° %s", Math.abs(SoundService.turn), SoundService.turn < 0 ? "left" : "right") : ""));
        power.setText(on ? "Stop" : "Start head-tracked sound");
        recentre.setEnabled(on);
        hold.setEnabled(!on);
        noise.setEnabled(!testing);
        String log = SoundService.logText();
        if (!log.equals(shown)) {
            output.setText(shown = log);
            scroll.post(() -> scroll.fullScroll(View.FOCUS_DOWN));
        }
        main.postDelayed(this::refresh, 200);
    }

    private void testNoise() {
        if (!allowed()) return;
        testing = true;
        SoundService.log("\nNoise cancelling test");
        new Thread(() -> {
            String result;
            try {
                result = new SonyTest(SoundService::log).run(getApplicationContext());
            } catch (Exception e) {
                result = "FAIL: " + Log.getStackTraceString(e);
            }
            SoundService.log(result);
            runOnUiThread(() -> testing = false);
        }, "noise").start();
    }
}
