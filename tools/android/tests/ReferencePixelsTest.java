package io.github.rippelz.rustudio;

import java.nio.ByteBuffer;
import java.util.Arrays;

import io.github.rippelz.rustudio.ReferencePixels.Plane;

/** Runs on a host JDK without an emulator or an Android framework stub. */
public final class ReferencePixelsTest {
    private static void expect(ReferencePixels frame, int w, int h, int... pixels) {
        if (frame.width != w || frame.height != h || !Arrays.equals(frame.pixels, pixels)) {
            throw new AssertionError("Got " + frame.width + "x" + frame.height
                    + " " + Arrays.toString(frame.pixels));
        }
    }

    public static void main(String[] args) {
        // Row padding, non-zero buffer position and a crop with an odd origin.
        ByteBuffer luma = ByteBuffer.allocateDirect(4 * 6 + 1);
        luma.position(1);
        int[] values = {16, 235, 81, 145, 41, 210};
        for (int i = 0; i < values.length; i++) {
            luma.put(1 + 6 * (1 + i / 3) + 1 + i % 3, (byte) values[i]);
        }
        Plane y = new Plane(luma, 6, 1);
        ByteBuffer uv = ByteBuffer.allocate(12);
        Arrays.fill(uv.array(), (byte) 128);
        Plane u = new Plane(uv, 6, 2);
        uv.position(1);
        Plane v = new Plane(uv, 6, 2);
        int a = 0xff000000, b = 0xffffffff, c = 0xff4c4c4c;
        int d = 0xff969696, e = 0xff1d1d1d, f = 0xffe2e2e2;
        expect(new ReferencePixels(y, u, v, 1, 1, 3, 2, 0, 224), 3, 2, a, b, c, d, e, f);
        expect(new ReferencePixels(y, u, v, 1, 1, 3, 2, 90, 224), 2, 3, d, a, e, b, f, c);
        expect(new ReferencePixels(y, u, v, 1, 1, 3, 2, 180, 224), 3, 2, f, e, d, c, b, a);
        expect(new ReferencePixels(y, u, v, 1, 1, 3, 2, 270, 224), 2, 3, c, f, b, e, a, d);
        expect(new ReferencePixels(y, u, v, 1, 1, 3, 2, 90, 2), 1, 2, d, f);
        // Interleaved chroma with independent row and pixel strides.
        uv.put(2, (byte) 90).put(3, (byte) 240);
        uv.put(8, (byte) 240).put(9, (byte) 110);
        expect(new ReferencePixels(y, u, v, 3, 1, 1, 1, 0, 1), 1, 1, 0xffff0000);
        expect(new ReferencePixels(y, u, v, 2, 2, 1, 1, 0, 1), 1, 1, 0xff0000ff);
        if (luma.position() != 1 || uv.position() != 1) throw new AssertionError("modified buffer position");
    }
}
