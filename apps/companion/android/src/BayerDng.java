package org.znsh.radio;

import java.io.IOException;
import java.io.RandomAccessFile;
import java.util.HashMap;
import java.util.Map;

/**
 * Fallback for a narrow subset of uncompressed, single-illuminant DNG.
 * Keep the file open only for this decode. No embedded preview is used.
 */
final class BayerDng {
    private final RandomAccessFile input;
    private final boolean little;
    private final int bytes, stripRows;
    private final long[] offsets;
    private final int[] cfa = new int[4];
    private final double[] black = new double[4], scale = new double[4], matrix;
    final int width, height, orientation;

    private static void require(boolean valid) throws IOException {
        if (!valid) throw new IOException("Unsupported or malformed DNG");
    }

    private int word(byte[] b, int i) {
        int a = b[i] & 255, c = b[i + 1] & 255;
        return little ? a | c << 8 : a << 8 | c;
    }

    private long number(byte[] b, int i) {
        long a = word(b, i), c = word(b, i + 2);
        return little ? a | c << 16 : a << 16 | c;
    }

    private byte[] read(long at, int size) throws IOException {
        require(at >= 0 && at <= input.length() - size);
        input.seek(at);
        byte[] result = new byte[size];
        input.readFully(result);
        return result;
    }

    private final class Directory {
        final Map<Integer, byte[]> fields = new HashMap<>();

        Directory(long at) throws IOException {
            require(at >= 8);
            int n = word(read(at, 2), 0);
            require(n > 0 && n <= 512);
            for (int i = 0; i < n; i++) {
                byte[] entry = read(at + 2 + 12L * i, 12);
                require(fields.put(word(entry, 0), entry) == null);
            }
        }

        boolean has(int tag) { return fields.containsKey(tag); }

        double[] values(int tag, int min, int max) throws IOException {
            byte[] entry = fields.get(tag);
            require(entry != null);
            int type = word(entry, 2);
            long count = number(entry, 4);
            require(count >= min && count <= max);
            int unit;
            switch (type) {
                case 1: unit = 1; break; // BYTE
                case 3: unit = 2; break; // SHORT
                case 4: case 13: unit = 4; break; // LONG or IFD
                case 5: case 10: unit = 8; break; // RATIONAL or SRATIONAL
                default: throw new IOException("Unsupported field type");
            }
            int size = Math.multiplyExact(unit, (int)count);
            byte[] data = size <= 4 ? entry : read(number(entry, 8), size);
            double[] out = new double[(int)count];
            for (int i = 0; i < count; i++) {
                int pos = (size <= 4 ? 8 : 0) + unit * i;
                if (unit == 1) out[i] = data[pos] & 255;
                else if (unit == 2) out[i] = word(data, pos);
                else if (unit == 4) out[i] = number(data, pos);
                else {
                    long n = number(data, pos), d = number(data, pos + 4);
                    if (type == 10) { n = (int)n; d = (int)d; }
                    require(d != 0);
                    out[i] = (double)n / d;
                }
            }
            return out;
        }

        double get(int tag, double fallback) throws IOException {
            return has(tag) ? values(tag, 1, 1)[0] : fallback;
        }
    }

    private static int bounded(double value, int max) throws IOException {
        require(value >= 1 && value <= max && value == (int)value);
        return (int)value;
    }

    BayerDng(RandomAccessFile file) throws IOException {
        input = file;
        byte[] header = read(0, 8);
        little = header[0] == 'I';
        require((little || header[0] == 'M') && header[0] == header[1] && word(header, 2) == 42);
        Directory root = new Directory(number(header, 4));
        require(root.values(50706, 4, 4)[0] == 1);
        Directory raw = root;
        if (root.get(262, 0) != 32803) {
            for (double address : root.values(330, 1, 16)) {
                require(address == (long)address);
                Directory sub = new Directory((long)address);
                if (sub.get(262, 0) == 32803 && sub.get(254, 0) == 0) { raw = sub; break; }
            }
        }
        require(raw.get(262, 0) == 32803 && raw.get(254, 0) == 0 && raw.get(277, 1) == 1
            && raw.get(259, 1) == 1 && raw.get(317, 1) == 1 && raw.get(266, 1) == 1
            && raw.get(339, 1) == 1 && raw.get(50711, 1) == 1);
        // Linearization tables, per-row corrections, crop and opcodes require a fuller pipeline.
        for (int tag : new int[]{50712, 50715, 50716, 51008, 51009, 51022})
            require(!raw.has(tag));
        width = bounded(raw.get(256, 0), 65535);
        height = bounded(raw.get(257, 0), 65535);
        require(width >= 2 && height >= 2 && (long)width * height <= 100000000L);
        orientation = bounded(raw.get(274, root.get(274, 1)), 8);
        if (raw.has(50829)) {
            double[] active = raw.values(50829, 4, 4);
            require(active[0] == 0 && active[1] == 0 && active[2] == height && active[3] == width);
        }
        if (raw.has(50719)) {
            double[] origin = raw.values(50719, 2, 2);
            require(origin[0] == 0 && origin[1] == 0);
        }
        if (raw.has(50720)) {
            double[] crop = raw.values(50720, 2, 2);
            require(crop[0] == width && crop[1] == height);
        }
        double bits = raw.get(258, 0);
        require(bits == 8 || bits == 16);
        bytes = (int)bits / 8;
        stripRows = bounded(Math.min(height, raw.get(278, height)), height);
        int strips = (height - 1) / stripRows + 1;
        double[] locations = raw.values(273, strips, strips);
        double[] lengths = raw.values(279, strips, strips);
        offsets = new long[strips];
        long end = input.length();
        for (int i = 0; i < strips; i++) {
            long length = (long)bytes * width * Math.min(stripRows, height - i * stripRows);
            require(lengths[i] == length && locations[i] >= 8 && locations[i] <= end - length
                && locations[i] == (long)locations[i]);
            offsets[i] = (long)locations[i];
        }

        double[] repeat = raw.values(33421, 2, 2), pattern = raw.values(33422, 4, 4);
        require(repeat[0] == 2 && repeat[1] == 2);
        if (raw.has(50710)) {
            double[] planes = raw.values(50710, 3, 3);
            require(planes[0] == 0 && planes[1] == 1 && planes[2] == 2);
        }
        double white = raw.get(50717, (1 << (8 * bytes)) - 1);
        require(white <= (1 << (8 * bytes)) - 1);
        int size = 1;
        if (raw.has(50713)) {
            double[] dim = raw.values(50713, 2, 2);
            require(dim[0] == dim[1] && (dim[0] == 1 || dim[0] == 2));
            size = (int)(dim[0] * dim[1]);
        }
        double[] levels = raw.has(50714) ? raw.values(50714, size, size) : new double[]{0};
        int greens = 0;
        for (int i = 0; i < 4; i++) {
            cfa[i] = bounded(pattern[i] + 1, 3) - 1;
            if (cfa[i] == 1) greens++;
            black[i] = levels[i % size];
            require(black[i] >= 0 && white > black[i]);
            scale[i] = 1 / (white - black[i]);
        }
        require(greens == 2 && cfa[0] + cfa[3] == 2 && cfa[1] + cfa[2] == 2);
        require(root.get(50778, 0) == 21 && !root.has(50722) && !root.has(50723)
            && !root.has(50727) && !root.has(50964));
        matrix = toRgb(root.values(50721, 9, 9), root.values(50728, 3, 3));
    }

    private static double[] toRgb(double[] a, double[] neutral) throws IOException {
        // ColorMatrix1 maps XYZ (D65 here) to the camera. Scale the observed
        // neutral to that camera's D65 response before inverting the matrix.
        double[] inverse = {
            a[4]*a[8]-a[5]*a[7], a[2]*a[7]-a[1]*a[8], a[1]*a[5]-a[2]*a[4],
            a[5]*a[6]-a[3]*a[8], a[0]*a[8]-a[2]*a[6], a[2]*a[3]-a[0]*a[5],
            a[3]*a[7]-a[4]*a[6], a[1]*a[6]-a[0]*a[7], a[0]*a[4]-a[1]*a[3]
        };
        double det = a[0]*inverse[0] + a[1]*inverse[3] + a[2]*inverse[6];
        require(Math.abs(det) > 1e-8);
        double[] rgb = {3.2405,-1.5371,-0.4985, -0.9693,1.8760,0.0415, 0.0557,-0.2040,1.0570};
        double[] out = new double[9];
        for (int j = 0; j < 3; j++) {
            double response = a[3*j]*0.95047 + a[3*j+1] + a[3*j+2]*1.08883;
            require(response > 0 && neutral[j] > 0);
            for (int i = 0; i < 3; i++) {
                double sum = 0;
                for (int k = 0; k < 3; k++) sum += rgb[3*i+k] * inverse[3*k+j];
                out[3*i+j] = sum * response / (det * neutral[j]);
                require(Math.abs(out[3*i+j]) <= 64);
            }
        }
        return out;
    }

    private static final int[] SRGB = new int[4097];
    static {
        for (int i = 0; i < SRGB.length; i++) {
            double x = i / 4096.0;
            SRGB[i] = (int)Math.round(255 * (x <= 0.0031308 ? x * 12.92 :
                1.055 * Math.pow(x, 1 / 2.4) - 0.055));
        }
    }

    private int channel(int i, double[] rgb) {
        double linear = matrix[i]*rgb[0] + matrix[i+1]*rgb[1] + matrix[i+2]*rgb[2];
        return SRGB[(int)(4096 * Math.max(0, Math.min(1, linear)) + 0.5)];
    }

    private static int center(int coord, int size, int target) {
        return (int)((2L * coord + 1) * size / (2 * target));
    }

    interface Sink {
        void row(int x, int y, int w, int h, int[] argb);
    }

    // Render the requested samples directly. The reusable row is consumed
    // synchronously, as a column for transposed EXIF orientations.
    void render(int w, int h, Sink sink) throws IOException {
        require(w >= 1 && h >= 1 && w <= width && h <= height);
        boolean flipX = orientation == 2 || orientation == 3 || orientation == 7 || orientation == 8;
        boolean flipY = orientation == 3 || orientation == 4 || orientation == 6 || orientation == 7;
        byte[][] rows = new byte[3][width * bytes];
        int[] loaded = {-1, -1, -1}, pixels = new int[w], count = new int[3];
        double[] rgb = new double[3];
        for (int i = 0; i < h; i++) {
            int y = center(i, height, h);
            int first = Math.max(0, y - 1), last = Math.min(height - 1, y + 1);
            for (int r = first; r <= last; r++) {
                if (loaded[r % 3] == r) continue;
                input.seek(offsets[r / stripRows] + (long)(r % stripRows) * width * bytes);
                input.readFully(rows[r % 3]);
                loaded[r % 3] = r;
            }
            for (int j = 0; j < w; j++) {
                int x = center(j, width, w);
                int known = cfa[2 * (y & 1) + (x & 1)];
                rgb[0] = rgb[1] = rgb[2] = 0;
                count[0] = count[1] = count[2] = 0;
                for (int r = first; r <= last; r++) {
                    byte[] row = rows[r % 3];
                    for (int p = Math.max(0, x - 1); p <= Math.min(width - 1, x + 1); p++) {
                        int index = 2 * (r & 1) + (p & 1), c = cfa[index];
                        if (c == known && (r != y || p != x)) continue;
                        int sample = bytes == 1 ? row[p] & 255 : word(row, 2 * p);
                        rgb[c] += (sample - black[index]) * scale[index];
                        count[c]++;
                    }
                }
                for (int c = 0; c < 3; c++) rgb[c] /= count[c];
                pixels[flipX ? w - 1 - j : j] = 0xff000000 | channel(0,rgb) << 16
                    | channel(3,rgb) << 8 | channel(6,rgb);
            }
            int line = flipY ? h - 1 - i : i;
            if (orientation >= 5) sink.row(line, 0, 1, w, pixels);
            else sink.row(0, line, w, 1, pixels);
        }
    }
}
