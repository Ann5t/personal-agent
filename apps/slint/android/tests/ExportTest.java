package lab.pa;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;

// Run with a plain JDK. The picker itself needs an installed Android build.
public final class ExportTest {
    private static final byte[] content = new byte[131073];

    private static void expect(boolean success, Export.Destination destination) {
        final boolean[] closed = {false};
        ByteArrayInputStream source = new ByteArrayInputStream(content) {
            @Override public void close() { closed[0] = true; }
        };
        if (Export.copy(source, destination) != success || !closed[0]) {
            throw new AssertionError("wrong export result or source not closed");
        }
    }

    public static void main(String[] args) throws IOException {
        // Saving the same print revision twice gives two distinct requests.
        if (!"text/html".equals(Export.mimeType(1)) || !"text/html".equals(Export.mimeType(2))) {
            throw new AssertionError("print copies must both be HTML");
        }
        // A subsequent attachment (even one named .html) or invitation has no print request.
        if (!"application/octet-stream".equals(Export.mimeType(0))) {
            throw new AssertionError("ordinary exports must keep the generic type");
        }

        content[content.length - 1] = 37;
        expect(false, () -> null);
        expect(false, () -> { throw new SecurityException("permission revoked"); });
        expect(false, () -> new OutputStream() {
            private int remaining = 65536;
            @Override public void write(int value) throws IOException {
                if (remaining-- == 0) throw new IOException("full");
            }
        });
        expect(false, () -> new ByteArrayOutputStream() {
            @Override public void close() throws IOException { throw new IOException("close failed"); }
        });
        Path path = Files.createTempFile("pa-print", ".html");
        try {
            expect(true, () -> Files.newOutputStream(path));
            if (!Arrays.equals(Files.readAllBytes(path), content)) throw new AssertionError("missing bytes");
        } finally {
            Files.delete(path);
        }
    }
}
