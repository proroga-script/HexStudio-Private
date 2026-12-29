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

    private static ReferencePixels.Plane plane(Image.Plane plane) {
        return new ReferencePixels.Plane(plane.getBuffer(), plane.getRowStride(), plane.getPixelStride());
    }

    private static void save(Image image, int rotation, int edge, File output) throws IOException {
        Rect crop = image.getCropRect();
        Image.Plane[] planes = image.getPlanes();
        ReferencePixels preview = new ReferencePixels(plane(planes[0]), plane(planes[1]), plane(planes[2]),
                crop.left, crop.top, crop.width(), crop.height(), rotation, edge);
        Bitmap bitmap = Bitmap.createBitmap(preview.pixels, preview.width, preview.height, Bitmap.Config.ARGB_8888);
        try (FileOutputStream file = new FileOutputStream(output)) {
            if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, file)) throw new IOException("PNG failed");
        } finally {
            bitmap.recycle();
        }
    }
}
