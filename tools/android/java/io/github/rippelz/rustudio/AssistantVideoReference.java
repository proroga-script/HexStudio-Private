package io.github.rippelz.rustudio;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RectF;
import android.media.MediaMetadataRetriever;
import android.net.Uri;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.Locale;

/**
 * Local, bounded visual evidence for the existing AI photo transport.
 * Runs only on the SAF-copy worker, never on the Android UI thread.
 * This is a sampled contact sheet, not a video decoder exposed to the model.
 */
final class AssistantVideoReference {
    private static final int[] SAMPLE_PERCENT = {2, 20, 38, 56, 74, 92};
    private static final long MAX_DURATION_MS = 10 * 60 * 1000;
    private static final int COLS = 3;
    private static final int TILE_W = 420;
    private static final int LABEL_H = 28;
    private static final int HEADER_H = 32;

    private AssistantVideoReference() {}

    static boolean isVideo(Context context, Uri uri, String name) {
        String mime = context.getContentResolver().getType(uri);
        if (mime != null && mime.toLowerCase(Locale.ROOT).startsWith("video/")) {
            return true;
        }
        String lower = name == null ? "" : name.toLowerCase(Locale.ROOT);
        return lower.endsWith(".mp4") || lower.endsWith(".mov")
                || lower.endsWith(".m4v") || lower.endsWith(".webm");
    }

    private static long metadataLong(MediaMetadataRetriever retriever, int key) {
        String value = retriever.extractMetadata(key);
        try {
            return value == null ? 0 : Long.parseLong(value);
        } catch (NumberFormatException ignored) {
            return 0;
        }
    }

    static long sampleTimeMs(long durationMs, int index) {
        return durationMs * SAMPLE_PERCENT[index] / 100;
    }

    static String create(Context context, Uri uri, String name) throws IOException {
        MediaMetadataRetriever retriever = new MediaMetadataRetriever();
        Bitmap sheet = null;
        File output = null;
        boolean success = false;
        try {
            // URI permission comes from the user's SAF file selection. No raw clip is uploaded.
            retriever.setDataSource(context, uri);
            long durationMs = metadataLong(retriever, MediaMetadataRetriever.METADATA_KEY_DURATION);
            if (durationMs <= 0 || durationMs > MAX_DURATION_MS) {
                throw new IOException("Choose a readable video under ten minutes.");
            }

            long width = metadataLong(retriever, MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH);
            long height = metadataLong(retriever, MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT);
            long rotation = metadataLong(retriever, MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION);
            boolean portrait = rotation == 90 || rotation == 270 ? width > height : height > width;
            int tileH = portrait ? 400 : 236;
            int rows = (SAMPLE_PERCENT.length + COLS - 1) / COLS;

            sheet = Bitmap.createBitmap(TILE_W * COLS, HEADER_H + rows * (tileH + LABEL_H),
                    Bitmap.Config.ARGB_8888);
            Canvas canvas = new Canvas(sheet);
            canvas.drawColor(Color.rgb(13, 15, 21));
            Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
            paint.setColor(Color.WHITE);
            paint.setTextSize(17);
            canvas.drawText("VIDEO REFERENCE | sampled frames, visual only | requested times approximate",
                    12, 22, paint);

            int decoded = 0;
            for (int i = 0; i < SAMPLE_PERCENT.length; i++) {
                long timeMs = sampleTimeMs(durationMs, i);
                float x = (i % COLS) * TILE_W;
                float y = HEADER_H + (i / COLS) * (tileH + LABEL_H);
                Bitmap frame = null;
                try {
                    // Android 9+ supports scaled extraction; at most one decoded frame is retained.
                    frame = retriever.getScaledFrameAtTime(timeMs * 1000,
                            MediaMetadataRetriever.OPTION_CLOSEST, TILE_W, tileH);
                    if (frame != null && frame.getWidth() > 0 && frame.getHeight() > 0) {
                        float scale = Math.min((TILE_W - 6f) / frame.getWidth(),
                                (tileH - 6f) / frame.getHeight());
                        float fw = frame.getWidth() * scale;
                        float fh = frame.getHeight() * scale;
                        float fx = x + (TILE_W - fw) * 0.5f;
                        float fy = y + (tileH - fh) * 0.5f;
                        canvas.drawBitmap(frame, null, new RectF(fx, fy, fx + fw, fy + fh), paint);
                        decoded++;
                    } else {
                        canvas.drawText("Frame unavailable", x + 12, y + 32, paint);
                    }
                } finally {
                    if (frame != null) frame.recycle();
                }
                canvas.drawText(String.format(Locale.ROOT, "Requested %.2f s", timeMs / 1000.0),
                        x + 9, y + tileH + 20, paint);
            }
            if (decoded < 2) {
                throw new IOException("The phone could not decode enough frames. Try a compatible MP4.");
            }

            String safeName = (name == null ? "clip" : name).replaceAll("[^a-zA-Z0-9._-]", "_");
            if (safeName.length() > 48) safeName = safeName.substring(0, 48);
            File dir = new File(context.getCacheDir(), "assistant-video-references");
            if (!dir.isDirectory() && !dir.mkdirs()) {
                throw new IOException("Unable to create the reference cache.");
            }
            output = File.createTempFile("video-reference-" + safeName + "-", ".jpg", dir);
            try (FileOutputStream stream = new FileOutputStream(output)) {
                if (!sheet.compress(Bitmap.CompressFormat.JPEG, 88, stream)) {
                    throw new IOException("Could not encode the reference sheet.");
                }
            }
            success = true;
            return output.getAbsolutePath();
        } catch (RuntimeException e) {
            throw new IOException("Unsupported or unreadable video", e);
        } finally {
            if (sheet != null) sheet.recycle();
            try { retriever.release(); } catch (Exception ignored) {}
            if (!success && output != null) output.delete();
        }
    }
}
