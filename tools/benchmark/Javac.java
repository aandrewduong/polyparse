// Times javac's parser on a folder, after the JVM has warmed up. See run.js.
import com.sun.source.util.JavacTask;
import java.net.URI;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import javax.tools.Diagnostic;
import javax.tools.DiagnosticCollector;
import javax.tools.JavaFileObject;
import javax.tools.SimpleJavaFileObject;
import javax.tools.ToolProvider;

class Javac {
    static class Source extends SimpleJavaFileObject {
        final String text;

        Source(Path path, String text) {
            super(URI.create("string:///" + path.getFileName()), Kind.SOURCE);
            this.text = text;
        }

        @Override
        public CharSequence getCharContent(boolean ignoreEncodingErrors) {
            return text;
        }
    }

    static boolean parse(List<Source> sources) throws Exception {
        var errors = new DiagnosticCollector<JavaFileObject>();
        var task = ToolProvider.getSystemJavaCompiler().getTask(null, null, errors, List.of("-proc:none"), null, sources);
        ((JavacTask) task).parse();
        return errors.getDiagnostics().stream().noneMatch(d -> d.getKind() == Diagnostic.Kind.ERROR);
    }

    public static void main(String[] args) throws Exception {
        var sources = new ArrayList<Source>();
        long bytes = 0;
        int rejected = 0;
        try (var paths = Files.list(Path.of(args[0]))) {
            for (var path : paths.toList()) {
                var source = new Source(path, Files.readString(path));
                if (parse(List.of(source))) {
                    sources.add(source);
                    bytes += Files.size(path);
                } else {
                    rejected++;
                }
            }
        }
        int passes = 0;
        double best = Double.POSITIVE_INFINITY;
        long end = System.nanoTime() + (long) (Double.parseDouble(args[1]) * 1e9);
        while (System.nanoTime() < end) {
            long start = System.nanoTime();
            parse(sources);
            best = Math.min(best, (System.nanoTime() - start) / 1e9);
            passes++;
        }
        System.out.printf(Locale.ROOT, "{\"mb\":%.3f,\"speed\":%.3f,\"passes\":%d,\"rejected\":%d}%n",
            bytes / 1e6, bytes / 1e6 / best, passes, rejected);
    }
}
