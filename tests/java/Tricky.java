package a.b.c;

import java.util.*;
import static java.lang.Math.*;
import static java.util.Map.Entry;
import module java.base;

@Deprecated(since = "1", forRemoval = true)
public abstract sealed class Tricky<T extends Number & Comparable<T>, U> extends Base<T>.Inner<U> implements A, B<T[]> permits C, D {
    public static final int X = 1, Y[] = { 1, 2, }, Z = 0x1F;
    private volatile transient long l = 0L, m = 1_000L, n = 0b11, o = 017;
    double d = 1.5e-3, e = .5, f = 1f, g = 1.d, h = 0x1.8p1;
    char c = 'a', q = '\'', r = '\u0041', s = '\t', t = '\101';
    String u = "a\"b\\", v = """
        text "quoted" \
        more \n
        """;
    static { X.y(); }
    { this.l = 1; }
    <V> Tricky(V v) { super(); }
    Tricky(int a, final @NonNull String... b) throws IOException, @X A.B { this(a); }
    protected abstract <V extends T> Map<String, ? super V> g(List<? extends V>[] a, int b[]) throws E;
    synchronized native strictfp void h();
    public int[] i()[] { return null; }
    void receiver(Tricky<T, U> this, int a) { }
    static void statements(int a) {
        int b = a, c[] = new int[3], d[][] = new int[2][], e[] = { };
        final var f = 1;
        @A int g;
        if (a > b) return; else if (b > a) { } else ;
        for (int i = 0, j = 1; i < j; i++, j--) { }
        for (;;) break;
        for (a = 0, b = 1; ; ) { }
        for (final String s : list) continue;
        while (true) { }
        do { a++; } while (a < 3);
        label: for (var x : y) { continue label; }
        switch (a) { case 1: case 2, 3: b(); break; default: c(); }
        switch (a) { case 1 -> b(); case 2, 3 -> { } default -> throw new E(); }
        int h = switch (o) { case Integer i when i > 1 -> i; case String s -> { yield 1; } case null, default -> 0; };
        int k = switch (o) { case 1: yield 2; default: yield 3; };
        switch (o) { case Point(int x, var y) when x > y -> { } case Box<String>(Point(_, _), String s) -> { } case E.A -> { } default -> { } }
        try { a(); } catch (final E | F ex) { } finally { }
        try (var r = open(); s; this.t) { }
        try (R r = open();) { } catch (E _) { }
        synchronized (this) { }
        throw new E("x", y);
    }
    static int expressions(Object o) {
        a = b = c; a += 1; a >>>= 2; a ^= b;
        x = a ? b : c ? d : e;
        x = a || b && c | d ^ e & f == g < h << i + j * k;
        x = a instanceof String && b instanceof String s && !(c instanceof Point(int p, _)) && d instanceof final E e;
        x = -a + +b - -c + ~d; x = !a; ++a; a--; 
        x = (int) a; x = (int) +1; x = (T) (b); x = (T[]) c; x = (A & B) () -> { }; x = (a) + b; x = (List<String>) d;
        x = new A(); y = new A<>(1) { void m() { } }; z = o.new B<C>(); w = new int[] { 1 }; v = new int[a][b][]; u = new <T>A();
        f = () -> 1; f = a -> a; f = (a, b) -> { return a; }; f = (int a, final B<C> b) -> a; f = (var a, var _) -> a;
        f = A::b; f = A::new; f = int[]::new; f = List<String>::size; f = super::m; f = this::<T>n; f = a.b()::c;
        a.b().c[1].d(); a.<T>b(); super.a(); this.b(); A.super.c(); A.this.d(); int.class.x(); A[].class.y();
        x = a < b; y = a < b == c > d; z = f(a < b, c > d);
        assert a : b; assert c;
        return switch (a) { default -> 1; };
    }
    class Inner { interface I { } enum E { } record R() { } }
    static class Local { void m() { class A { } record B(int a) { } interface C { } enum D { } } }
    enum Planet implements A { EARTH(1) { @Override void a() { } }, @X MARS, ; private Planet(int... a) { } static int b; }
    enum Empty { ; }
    interface Shape<T> extends A, B { int X = 1; void a(); default int b() { return 1; } static void c() { } private void d() { } }
    record Point(@A int x, String... y) implements B { static int z; Point { x = 1; } Point(int a) { this(a, ""); } int m() { return x; } }
    @interface Anno { int a() default 1; String[] b() default { }; Class<?> c(); Other d() default @Other(1); }
    @A @B(1) @C({ 1, 2 }) @D(a = 1, b = @E) int annotated;
    List<@A String> typeAnnotated; Map.@A Entry<K, V> qualified; int @A [] array;
}

non-sealed class C extends Tricky { }
final class D { }
;
