package io.github.rippelz.rustudio;

import java.nio.ByteBuffer;

/** Limited-range BT.601 approximation for YUV_420_888 reference previews.
 * Cache plane metadata once and only read pixels used at preview resolution. */
final class ReferencePixels {
    static final class Plane {
        private final ByteBuffer data;
        private final int rowStride, pixelStride;

        Plane(ByteBuffer data, int rowStride, int pixelStride) {
            this.data = data.slice();
            this.rowStride = rowStride;
            this.pixelStride = pixelStride;
        }

        int sample(int x, int y) {
            return data.get(y * rowStride + x * pixelStride) & 255;
        }
    }

    final int width, height;
    final int[] pixels;

    private static int channel(int value) {
        return Math.max(0, Math.min(255, (value + 128) >> 8));
    }

    ReferencePixels(Plane y, Plane u, Plane v, int left, int top, int cropWidth, int cropHeight,
                    int rotation, int edge) {
        if (cropWidth <= 0 || cropHeight <= 0 || edge <= 0) {
            throw new IllegalArgumentException("Empty video crop or preview");
        }
        int scale = Math.max(edge, Math.max(cropWidth, cropHeight));
        int w = Math.max(1, cropWidth * edge / scale);
        int h = Math.max(1, cropHeight * edge / scale);
        pixels = new int[w * h];
        for (int j = 0; j < h; j++) {
            for (int i = 0; i < w; i++) {
                int x = left + (int) ((2L * i + 1) * cropWidth / (2 * w));
                int row = top + (int) ((2L * j + 1) * cropHeight / (2 * h));
                int luma = 298 * (y.sample(x, row) - 16);
                int cb = u.sample(x / 2, row / 2) - 128;
                int cr = v.sample(x / 2, row / 2) - 128;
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
        width = swap ? h : w;
        height = swap ? w : h;
    }
}
