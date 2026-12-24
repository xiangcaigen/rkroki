import java.io.*;
import java.nio.charset.StandardCharsets;
import net.sourceforge.plantuml.FileFormat;
import net.sourceforge.plantuml.FileFormatOption;
import net.sourceforge.plantuml.SourceStringReader;

/** One JVM, one request at a time. Frames carry a format byte and UTF-8 source. */
public final class PlantumlWorker {
    public static void main(String[] args) throws IOException {
        var input = new DataInputStream(new BufferedInputStream(System.in));
        var output = new DataOutputStream(new BufferedOutputStream(System.out));
        while (true) {
            int length;
            try { length = input.readInt(); } catch (EOFException end) { return; }
            if (length < 2 || length > 262145) throw new IOException("Invalid frame size");
            var format = switch (input.readUnsignedByte()) {
                case 0 -> FileFormat.SVG;
                case 1 -> FileFormat.PNG;
                default -> throw new IOException("Unknown format");
            };
            var source = new byte[length - 1];
            input.readFully(source);
            var reader = new SourceStringReader(new String(source, StandardCharsets.UTF_8));
            var image = new ByteArrayOutputStream();
            var result = reader.outputImage(image, new FileFormatOption(format));
            if (result == null || result.getDescription().contains("Error"))
                throw new IOException("Render failed: " + result);
            output.writeByte(0);
            output.writeInt(image.size());
            image.writeTo(output);
            output.flush();
        }
    }
}
