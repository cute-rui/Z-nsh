package org.znsh.radio;

import java.io.IOException;
import java.io.RandomAccessFile;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;

// Runs against the same unmodified CI chart passed to the Android emulator.
public final class BayerCheck {
    private static void require(boolean ok) {
        if (!ok) throw new AssertionError();
    }

    private static void check(BayerDng raw, int factor) throws IOException {
        int width = 160 / factor, height = 96 / factor;
        int[][] pixels = new int[height][width];
        raw.render(width, height, (x, y, w, h, row) -> {
            require(x == 0 && h == 1 && w == width);
            System.arraycopy(row, 0, pixels[y], 0, width);
        });
        for (int[] row : pixels) for (int p : row) require((p >>> 24) == 255);
        require(pixels[0][0] == 0xff000000);
        int[] levels = {0, 4800, 16500, 37000, 63000};
        for (int k = 0; k < levels.length; k++) {
            double v = levels[k] / 65535.0;
            int expected = v == 0 ? 0 : (int)Math.round(255 * (1.055 * Math.pow(v, 1 / 2.4) - 0.055));
            int p = pixels[16 / factor][(16 + k * 32) / factor];
            for (int shift = 0; shift < 24; shift += 8)
                require(Math.abs(((p >>> shift) & 255) - expected) <= 1);
        }
        int p = pixels[48 / factor][80 / factor];
        require(((p >>> 8) & 255) > (p & 255) && (p & 255) > ((p >>> 16) & 255));
        p = pixels[80 / factor][80 / factor];
        require((p & 255) > ((p >>> 16) & 255) && ((p >>> 16) & 255) > ((p >>> 8) & 255));
    }

    private static void reject(byte[] data) throws IOException {
        Path file = Files.createTempFile("damaged", ".dng");
        try {
            Files.write(file, data);
            try (RandomAccessFile input = new RandomAccessFile(file.toFile(), "r")) {
                new BayerDng(input);
                throw new AssertionError("Accepted damaged DNG");
            } catch (IOException expected) { }
        } finally {
            Files.deleteIfExists(file);
        }
    }

    public static void main(String[] args) throws IOException {
        try (RandomAccessFile file = new RandomAccessFile(args[0], "r")) {
            BayerDng raw = new BayerDng(file);
            require(raw.width == 160 && raw.height == 96);
            check(raw, 1);
            check(raw, 4);
        }
        byte[] data = Files.readAllBytes(Path.of(args[0]));
        reject(Arrays.copyOf(data, data.length / 2));
        Arrays.fill(data, 4, 8, (byte)0xff);
        reject(data);
    }
}
