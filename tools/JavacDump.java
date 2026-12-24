// Prints the position of selected nodes in javac's tree, for compare_javac.js.
// Reads file paths from standard input. Lines: "F path errors message" then "kind start end".
import com.sun.source.tree.*;
import com.sun.source.util.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import javax.tools.*;

public class JavacDump {
    static final Map<Tree.Kind, String> KINDS = new EnumMap<>(Tree.Kind.class);

    static {
        String[] pairs = {
            "METHOD_INVOCATION MethodInvocation", "MEMBER_REFERENCE MethodReference", "LAMBDA_EXPRESSION LambdaExpression",
            "CONDITIONAL_EXPRESSION ConditionalExpression", "TYPE_CAST CastExpression", "INSTANCE_OF InstanceOfExpression",
            "PARENTHESIZED ParenthesizedExpression", "ARRAY_ACCESS ArrayAccess", "NEW_CLASS ClassInstanceCreation",
            "ASSIGNMENT AssignmentExpression", "IF IfStatement", "FOR_LOOP ForStatement", "ENHANCED_FOR_LOOP ForEachStatement",
            "WHILE_LOOP WhileStatement", "TRY TryStatement", "RETURN ReturnStatement", "THROW ThrowStatement",
            "SWITCH SwitchStatement", "SWITCH_EXPRESSION SwitchExpression", "SYNCHRONIZED SynchronizedStatement",
            "LABELED_STATEMENT LabeledStatement", "YIELD YieldStatement", "WILDCARD_", "ANNOTATION Annotation",
            "TYPE_ANNOTATION Annotation", "PARAMETERIZED_TYPE Parameterized", "UNION_TYPE UnionType", "ENUM EnumDeclaration",
            "INTERFACE InterfaceDeclaration", "RECORD RecordDeclaration", "DECONSTRUCTION_PATTERN RecordPattern", "CASE SwitchCase",
            "LESS_THAN BinaryExpression", "GREATER_THAN BinaryExpression", "MULTIPLY BinaryExpression", "MINUS BinaryExpression",
            "CONDITIONAL_AND BinaryExpression", "CONDITIONAL_OR BinaryExpression", "EQUAL_TO BinaryExpression", "DIVIDE BinaryExpression",
            "AND BinaryExpression", "OR BinaryExpression", "RIGHT_SHIFT BinaryExpression", "UNSIGNED_RIGHT_SHIFT BinaryExpression",
        };
        for (String p : pairs) {
            String[] a = p.split(" ");
            if (a.length == 2) KINDS.put(Tree.Kind.valueOf(a[0]), a[1]);
        }
    }

    public static void main(String[] args) throws Exception {
        List<File> files = new ArrayList<>();
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
        for (String l; (l = in.readLine()) != null; ) files.add(new File(l));
        PrintStream out = new PrintStream(new BufferedOutputStream(new FileOutputStream(FileDescriptor.out), 1 << 16), false, "UTF-8");
        JavaCompiler compiler = ToolProvider.getSystemJavaCompiler();
        StandardJavaFileManager fm = compiler.getStandardFileManager(null, null, StandardCharsets.UTF_8);
        for (File f : files) {
            int[] errors = {0};
            String[] first = {""};
            DiagnosticListener<JavaFileObject> dl = d -> { if (d.getKind() == Diagnostic.Kind.ERROR && errors[0]++ == 0) first[0] = d.getLineNumber() + ": " + d.getMessage(Locale.ROOT).replaceAll("\\s+", " "); };
            JavacTask task = (JavacTask) compiler.getTask(new PrintWriter(Writer.nullWriter()), fm, dl, List.of("-proc:none"), null, fm.getJavaFileObjects(f));
            CompilationUnitTree unit = task.parse().iterator().next();
            SourcePositions pos = Trees.instance(task).getSourcePositions();
            StringBuilder sb = new StringBuilder();
            new TreeScanner<Void, Void>() {
                // javac keeps the parentheses that belong to these statements.
                final Set<Tree> syntax = Collections.newSetFromMap(new IdentityHashMap<>());
                @Override public Void scan(Tree t, Void v) {
                    if (t instanceof IfTree x) syntax.add(x.getCondition());
                    if (t instanceof WhileLoopTree x) syntax.add(x.getCondition());
                    if (t instanceof DoWhileLoopTree x) syntax.add(x.getCondition());
                    if (t instanceof SwitchTree x) syntax.add(x.getExpression());
                    if (t instanceof SwitchExpressionTree x) syntax.add(x.getExpression());
                    if (t instanceof SynchronizedTree x) syntax.add(x.getExpression());
                    if (t != null && !syntax.contains(t)) {
                        String k = KINDS.get(t.getKind());
                        if (k != null) sb.append(k).append(' ').append(pos.getStartPosition(unit, t)).append(' ').append(pos.getEndPosition(unit, t)).append('\n');
                    }
                    return super.scan(t, v);
                }
            }.scan(unit, null);
            out.println("F\t" + f.getPath() + "\t" + errors[0] + "\t" + first[0]);
            out.print(sb);
        }
        out.flush();
    }
}
