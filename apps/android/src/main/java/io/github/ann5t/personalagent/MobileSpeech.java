package io.github.ann5t.personalagent;

import android.app.Activity;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import android.speech.RecognizerIntent;
import android.speech.tts.TextToSpeech;
import android.speech.tts.UtteranceProgressListener;
import android.speech.tts.Voice;
import java.util.ArrayList;
import java.util.Locale;
import java.util.Set;

/** One system dictation activity or offline voice at a time. Called on the UI thread. */
final class MobileSpeech {
    static final int REQUEST = 110;
    interface Result {
        void send(String id, String status, String value);
    }

    private final Activity activity;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private final Result result;
    private String listening;
    private TextToSpeech engine;
    private String playing;
    private int generation;

    MobileSpeech(Activity activity, Result result) {
        this.activity = activity;
        this.result = result;
    }

    boolean hasRecognition() {
        try {
            return new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .resolveActivity(activity.getPackageManager()) != null;
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    boolean hasReader() {
        try {
            return !activity.getPackageManager()
                .queryIntentServices(new Intent(TextToSpeech.Engine.INTENT_ACTION_TTS_SERVICE), 0).isEmpty();
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    void dictate(String id) {
        if (listening != null) {
            result.send(id, "failed", "");
            return;
        }
        stop();
        listening = id;
        try {
            Intent intent = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
            intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
            intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag());
            intent.putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true);
            intent.putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1);
            intent.putExtra(RecognizerIntent.EXTRA_PROMPT, "识别后放入草稿");
            activity.startActivityForResult(intent, REQUEST);
        } catch (RuntimeException ignored) {
            listening = null;
            result.send(id, "failed", "");
        }
    }

    void receive(int code, Intent data) {
        String id = listening;
        listening = null;
        if (id == null) return;
        if (code == Activity.RESULT_CANCELED) {
            result.send(id, "cancelled", "");
            return;
        }
        if (code == Activity.RESULT_OK && data != null) {
            try {
                ArrayList<String> words = data.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS);
                if (words != null && !words.isEmpty() && words.get(0) != null && !words.get(0).trim().isEmpty()) {
                    String text = words.get(0).trim();
                    if (text.length() <= 20000) {
                        result.send(id, "dictated", text);
                        return;
                    }
                }
            } catch (RuntimeException ignored) { }
        }
        result.send(id, "failed", "");
    }

    void read(String id, String text, String language) {
        if (listening != null || text == null || text.isEmpty() ||
            text.length() > TextToSpeech.getMaxSpeechInputLength() ||
            !("zh".equals(language) || "en".equals(language))) {
            result.send(id, "failed", "");
            return;
        }
        if (engine != null && playing == null) {
            playing = id;
            speak(id, text);
            return;
        }
        stop();
        playing = id;
        int attempt = generation;
        try {
            engine = new TextToSpeech(activity.getApplicationContext(), status ->
                ui.post(() -> {
                    if (generation != attempt || !id.equals(playing)) return;
                    if (status != TextToSpeech.SUCCESS || !setup(language)) {
                        finish(id, false);
                        return;
                    }
                    speak(id, text);
                }));
        } catch (RuntimeException ignored) {
            finish(id, false);
        }
    }

    private boolean setup(String language) {
        try {
            Set<Voice> voices = engine.getVoices();
            if (voices == null) return false;
            Voice best = null;
            for (Voice voice : voices) {
                if (voice.isNetworkConnectionRequired() || !voice.getLocale().getLanguage().equals(language)
                    || (voice.getFeatures() != null && voice.getFeatures().contains(
                        TextToSpeech.Engine.KEY_FEATURE_NOT_INSTALLED))) continue;
                if (best == null || voice.getLocale().equals(Locale.getDefault()) ||
                    (!best.getLocale().equals(Locale.getDefault()) && best.getQuality() < voice.getQuality()))
                    best = voice;
            }
            if (best == null || engine.setVoice(best) != TextToSpeech.SUCCESS) return false;
            Voice actual = engine.getVoice();
            if (actual == null || actual.isNetworkConnectionRequired()) return false;
            return engine.setOnUtteranceProgressListener(new UtteranceProgressListener() {
                @Override public void onStart(String id) { }
                @Override public void onDone(String id) { ui.post(() -> finish(id, true)); }
                @Override public void onError(String id) { ui.post(() -> finish(id, false)); }
                @Override public void onStop(String id, boolean interrupted) {
                    ui.post(() -> finish(id, false));
                }
            }) == TextToSpeech.SUCCESS;
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    private void speak(String id, String text) {
        try {
            if (engine.speak(text, TextToSpeech.QUEUE_FLUSH, null, id) == TextToSpeech.SUCCESS) return;
        } catch (RuntimeException ignored) { }
        finish(id, false);
    }

    private void finish(String id, boolean success) {
        if (!id.equals(playing)) return;
        playing = null;
        if (!success) stop();
        result.send(id, success ? "done" : "failed", "");
    }

    void stop() {
        generation++;
        playing = null;
        if (engine == null) return;
        try { engine.stop(); } catch (RuntimeException ignored) { }
        try { engine.shutdown(); } catch (RuntimeException ignored) { }
        engine = null;
    }
}
