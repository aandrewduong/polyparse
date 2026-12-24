def heredocs(name)
  a = <<~ONE + <<-'TWO' + <<THREE
    first #{name}
      indented\tcode

    #{<<~INNER.upcase}
      inner
    INNER
    last
  ONE
    raw \n #{name}
    TWO
three
THREE
  sql(<<~SQL, id: 1).each { |row| p row }
    select "x" from 'y'
  SQL
  [<<~A, <<~B].join
    a
  A
    b
  B
end

x = 5
y = 2
puts x /y
puts x / y
puts x -y
puts x *y
puts x [0]
puts x ? 1 : 2
puts(x ?1: 2)
z = x<y ? x : y
w = x %y
foo /y/i, 1
foo %w[a b], 1
foo -y
foo - y
foo *y
foo &y
foo [y]
foo ?a, ?b
foo ::Bar
foo::Bar
foo :bar
foo(:a ? :b : :c)
foo x ? y : z
foo y: x ? 1 : 2, z: 3
foo x: y, &blk
foo x do |y; q, r| q = y end
foo (1), 2
foo (1) + 2
foo (1).abs
foo(1).abs
foo ()
foo {}
foo { }
foo do end
foo.bar = 1, 2
foo.bar, baz[0], @a, $b, C, D::E, ::F, *rest = 1, *y
a, (b, (c, *d)), = 1
a = b = c = 3
a = b, *c
a += b rescue 1
a = raise rescue 2
a ||= b && c
a &&= !b
a = b if c or d
a = (b; c)
a = begin 1 end
a = if x then 1 end
a = case x when 1 then 2 end
a = while true do break 1, 2 end
a = def m = 1
a = [*b, **c, d: 1, "e" => 2]
a = {**b, c:, "d": 1, "e#{1}": 2, f => g}
a[1, 2] = 3
a[*b] += 1
a[b: 1]
a.b[1].c ||= {}
a&.b ||= 1
A ||= 1
A::B ||= 1
::A = 1
self[0]
self.class::X
not a
not(a)
not()
!a.b?
!(a && b)
-a.b
-1.abs
- 1
-2 ** 2
+a
~a & 1
!a == b
a == !b
a && !b || c
a and b || c or not d
a <=> b
a === b
a =~ /x/
a !~ /x/
a..b
(a..)
(..a)
a...b
[a.., 1]
if a..b then c end
a if b.. c
a ? b ? 1 : 2 : 3
a ? b.c : d.e
a ? [1] : [2]
a ?
  1 :
  2
a ? "b": "c"
a ? b : c.d ? e : f
a.b? ? 1 : 2
p a, b do end
p(a) { |x| x }
p a.b { 1 }
p a.b { 1 }.c do end
p a { 1 }, b
p a b c
p a b, c
p a(b), c
p a.b c, d
p a: 1 do end
p -> { 1 }
p ->(a, b = 1, *c, d:, e: 2, **f, &g) { a }
p ->a, b { a }
p -> do end
p lambda { |x| x }
p proc do |x| x end
return if a
return a if b
return a, *b
return [a]
return (a)
return -1
return :a
return({ a: 1 })
return not(a)
loop do
  break
  break 1, 2 if a
  next
  next 1
  redo
  begin; rescue; retry; end
end
def yields
  yield
  yield a, b: 1
  yield(a) + 1
  yield [a]
  a = yield b
  a = yield(b).c
end
super
super a
super()
super(a) { }
super.a
super { }
defined? a
defined?(a) && b
defined? a && b
defined?(@a).nil?
alias a b
alias :a :"b#{1}"
alias $a $b
alias + -
undef a, :b, []
BEGIN { a }
END { a }
while a do b end
while a
  b
end
until a && b do c end
begin a end while b
begin; a; end until b
a while b
for a in b do c end
for a, (b, c) in d; e; end
for @a in 1..2 do end
loop do break if a end
case; when a; end
case a when b, *c then d else e end
case a
in 1 then 2
in 1..2 | "a".."b" then 3
in :a | nil | true then 4
in a then 5
in A then 6
in A::B then 7
in A(1) then 8
in A(a:) then 9
in A[] then 10
in A() then 11
in [a, *b, c] then 12
in [*, a, *] then 13
in {a: 1} then 14
in {a: 1, **b} then 15
in {} then 16
in a: 1, b: then 17
in a, b then 18
in *a, b then 19
in a, then 20
in ^a then 21
in ^(a + 1) then 22
in ^@a then 23
in [a] => b then 24
in (1 | 2) => c then 25
in /x/ | %w[a] | -1 then 26
in "a": 1 then 27
in ->(x) { x } then 28
in {a: nil} if b then 29
else 30
end
a => b
a => [b, c]
a => {b:}
a in {b: Integer => c}
a in [b, *]
p((a in b))
x = (a in b)
a in b and c
"\C-a\ca\xC2\xB6"
"a" "b"
"a" 'b' "c#{1}"
"\a\b\e\f\n\r\s\t\v\0\101\x41\u0041\u{41 1F600}\#{a}\"\\\q"
'\a\'\\'
"#a #@a #@@a #$a #$1 # #{}"
"#{a "b#{c}"}"
"a
b"
%q(a(b)c) + %Q[a#{b}] + %(a) + %<a> + %|a|
%w(a\ b #{c} (d))
%W(a#{b}c \t d)
%i(a b)
%I(a#{b})
%s(a b)
%x(ls #{a})
`ls`
/a\/b/
/a#{b}c/o
/[\/]/x
%r{a/b{2}}m
/(?<year>\d+)/ =~ a
year /2
:a
:a?
:a=
:[]
:[]=
:+
:-@
:!
:<=>
:==
:"a b"
:"a#{b}"
:'a'
:@a
:@@a
:$a
:if
:A
?a
?\n
?\s
?\u0041
?あ
1
1_000
0b11
0o17
017
0xff
0d10
1.5
1e3
1.5e-3
1r
1.5r
2i
2ri
@a
@@a
$a
$1
$~
$!
$-w
__FILE__
__LINE__
__ENCODING__
__method__
nil
true
false
self
a.b
a.b.c
a&.b
a::b
a.b 1
a.b(1)
a.b(1) { }
a.b 1 do end
a.()
a::()
a.class
a.if
a.nil?
a.b!
a.+ 1
a.+(1)
a.!
a.[](1)
a.B
a.B 1
a::B 1
a
  .b
  .c(1)
a.
  b
a
  # comment
  .b
a
  &.b
a +
  b
a &&
  b
a \
  b
def a; end
def a() end
def a(b) end
def a b, c = 1
end
def a(b, c = 1, *d, e, f:, g: 1, **h, &i) end
def a((b, c), d) end
def a(*) = b(*)
def a(**) = b(**)
def a(&) = b(&)
def a(...) = b(...)
def a(b, ...) = c(b, ...)
def a(**nil) end
def a(b:, c: b) end
def self.a; end
def A::b; end
def self::c d; end
def a b:, do: nil,
      return: 1, in: 2
end
def a(b,
      if: nil) = binding
def a.b; end
def A.b; end
def a=(b); end
def a? = true
def a! = b 1
def +(a) = a
def -@; end
def []=(a, b); end
def `(a); end
def if; end
def self.class; end
def a = b rescue c
def a
  b
rescue
  c
end
private def a; end
class A; end
class A < B; end
class A::B < C::D; end
class ::A; end
class A < Struct.new(:a); end
class << self; self; end
module A; end
module A::B; end
puts [1, 2].map do |a| a end
puts [1, 2].sum { |a| a }
puts(<<~X.lines.map { |l| l.strip }, 1)
  a
X
it "a" do b end
[1].each { p _1 }
[1].each { p it }
a = ->x { x }.(1)
a.b(&:c)
a.b(&method(:c))
a.b(*c, **d, &e)
a.b(c, d: 1, "e" => 2, **f)
a.b c => d, e: 1
a(b,
  c,
)
puts [
  1,
], 2
{ a: 1 }.each { }
{ "a": 1, b => 2 }
{}
puts({})
puts a: 1
puts({ a: 1 })
a = { b: ->(x) { x }, c: proc { |x| x } }
a = b ? { c: 1 } : {}
a = b.c do |d| d end
a = b c do |d| d end
a = b c, d: 1 do end
a = b(c) do end.e
a <<= 1
a **= 2
a << b << c
a << "b" if c
a <<b
a | b
a || b
a ^ b & c
a > b
a >= b
a >> b
a % b
a ** -b
a[1..]
a[..1]
a[1..-2]
a[-1]
a[0][1]
a.b[0]
a[0].b
a.b = c.d 1
a.b = c d
a = b c, d
a = super b
a = not(b)
raise A, "b" unless c
raise A.new(b), "c"
raise "a" if b && c
puts "a" if b unless c
puts "a: %d" % 1
puts "a" + "b" * 2
puts "a".b, c
puts :a, :b
puts !a
puts -a
puts a ? b : c
puts (a ? b : c)
puts a, b if c
puts a && b
puts a || b, c
puts a..b
puts __FILE__
puts <<~A
  x #{a}
    y
	tab
A
def z
  ::Foo::Bar.new
end
def z; ((a, b) = c); (a, b), = c; end
