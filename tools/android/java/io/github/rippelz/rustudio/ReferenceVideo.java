package io.github.rippelz.rustudio;

import android.graphics.Bitmap;
import android.graphics.ImageFormat;
import android.graphics.Rect;
import android.media.Image;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.os.SystemClock;

import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;

/** Synchronous worker-only decoder. Use output buffer timestamps so reordered
 * and variable-rate frames retain presentation order. No Surface or UI work. */
final class ReferenceVideo {
    static String decode(String request) {
        MediaExtractor source = new MediaExtractor();
        try {
            JSONObject opts = new JSONObject(request);
            File dir = new File(opts.getString("dir"));
            try (FileInputStream input = new FileInputStream(new File(dir, "clip"))) {
                source.setDataSource(input.getFD());
            }
            for (int i = 0; i < source.getTrackCount(); i++) {
                MediaFormat format = source.getTrackFormat(i);
                String mime = format.getString(MediaFormat.KEY_MIME);
                if (mime == null || !mime.startsWith("video/")) continue;
                int width = format.getInteger(MediaFormat.KEY_WIDTH);
                int height = format.getInteger(MediaFormat.KEY_HEIGHT);
                if (width < 1 || height < 1 || (long) width * height > opts.getInt("maxPixels")) {
                    return "Video dimensions exceed the reference budget (up to 1920×1080 pixels).";
                }
                source.selectTrack(i);
                int rotation = format.containsKey(MediaFormat.KEY_ROTATION)
                        ? format.getInteger(MediaFormat.KEY_ROTATION) : 0;
                format.setInteger(MediaFormat.KEY_ROTATION, 0);
                format.setInteger(MediaFormat.KEY_COLOR_FORMAT,
                        MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible);
                // A corrupt file must not request arbitrarily large input buffers.
                format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, width * height * 2);
                MediaCodec codec = MediaCodec.createDecoderByType(mime);
                try {
                    codec.configure(format, null, null, 0);
                    codec.start();
                    read(source, codec, dir, rotation, opts);
                    return "OK";
                } finally {
                    codec.release();
                }
            }
            return "No video track.";
        } catch (Exception e) {
            return "Android video decode failed: " + e;
        } finally {
            source.release();
        }
    }

    private static void read(MediaExtractor source, MediaCodec codec, File dir, int rotation,
                             JSONObject opts) throws Exception {
        long deadline = SystemClock.elapsedRealtime() + opts.getLong("timeoutMs");
        long spacing = opts.getLong("intervalUs");
        int limit = opts.getInt("frames");
        int maxFrames = opts.getInt("maxFrames");
        int maxPixels = opts.getInt("maxPixels");
        int edge = opts.getInt("edge");
        int queued = 0, saved = 0;
        boolean ended = false;
        long previous = 0;
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        while (saved < limit) {
            if (SystemClock.elapsedRealtime() >= deadline) throw new IOException("timeout");
            if (!ended) {
                int index = codec.dequeueInputBuffer(5_000);
                if (index >= 0) {
                    ByteBuffer buffer = codec.getInputBuffer(index);
                    if (queued >= maxFrames || source.getSampleTime() < 0) {
                        ended = true;
                        codec.queueInputBuffer(index, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM);
                    } else {
                        if (source.getSampleSize() > buffer.capacity()) throw new IOException("sample too large");
                        int bytes = source.readSampleData(buffer, 0);
                        if (bytes < 0) throw new IOException("truncated sample");
                        codec.queueInputBuffer(index, 0, bytes, source.getSampleTime(), 0);
                        source.advance();
                        queued++;
                    }
                }
            }
            int index = codec.dequeueOutputBuffer(info, 5_000);
            if (index < 0) continue;
            try {
                long pts = info.presentationTimeUs;
                if (info.size > 0 && (info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0
                        && (saved == 0 || (pts > previous && pts - previous >= spacing))) {
                    try (Image image = codec.getOutputImage(index)) {
                        if (image == null || image.getFormat() != ImageFormat.YUV_420_888
                                || (long) image.getWidth() * image.getHeight() > maxPixels) {
                            throw new IOException("expected 8-bit 4:2:0 video within the pixel budget");
                        }
                        save(image, rotation, edge, new File(dir, pts + ".png"));
                    }
                    saved++;
                    previous = pts;
                }
                if ((info.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) break;
            } finally {
                codec.releaseOutputBuffer(index, false);
            }
        }
    }

    private static int channel(int value) {
        return Math.max(0, Math.min(255, (value + 128) >> 8));
    }

    private static int sample(Image.Plane plane, ByteBuffer buffer, int x, int y) {
        return buffer.get(buffer.position() + y * plane.getRowStride() + x * plane.getPixelStride()) & 255;
    }

    // Approximate limited-range BT.601 for analysis previews. Read only output
    // pixels at preview resolution, respecting crop, orientation and plane stride.
    private static void save(Image image, int rotation, int edge, File output) throws IOException {
        Rect crop = image.getCropRect();
        Image.Plane[] planes = image.getPlanes();
        ByteBuffer y = planes[0].getBuffer(), u = planes[1].getBuffer(), v = planes[2].getBuffer();
        int scale = Math.max(edge, Math.max(crop.width(), crop.height()));
        int w = Math.max(1, crop.width() * edge / scale);
        int h = Math.max(1, crop.height() * edge / scale);
        int[] pixels = new int[w * h];
        for (int j = 0; j < h; j++) {
            for (int i = 0; i < w; i++) {
                int x = crop.left + (int) ((2L * i + 1) * crop.width() / (2 * w));
                int row = crop.top + (int) ((2L * j + 1) * crop.height() / (2 * h));
                int luma = 298 * (sample(planes[0], y, x, row) - 16);
                int cb = sample(planes[1], u, x / 2, row / 2) - 128;
                int cr = sample(planes[2], v, x / 2, row / 2) - 128;
                int index;
                switch (rotation) {
                    case 90: index = i * h + h - 1 - j; break;
                    case 180: index = (h - 1 - j) * w + w - 1 - i; break;
                    case 270: index = (w - 1 - i) * h + j; break;
                    default: index = j * w + i;
                }
                pixels[index] = 0xff000000 | channel(luma + 409 * cr) << 16
                        | channel(luma - 100 * cb - 208 * cr) << 8 | channel(luma + 516 * cb);
            }
        }
        boolean swap = rotation == 90 || rotation == 270;
        Bitmap bitmap = Bitmap.createBitmap(pixels, swap ? h : w, swap ? w : h, Bitmap.Config.ARGB_8888);
        try (FileOutputStream file = new FileOutputStream(output)) {
            if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, file)) throw new IOException("PNG failed");
        } finally {
            bitmap.recycle();
        }
    }
}
