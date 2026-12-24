#!/usr/bin/env ruby
# -*- coding: utf-8 -*-
$LOAD_PATH.unshift File.expand_path("../lib", __dir__) unless $LOAD_PATH.include?(File.expand_path("../lib", __dir__))
%w[set time ostruct].each { |lib| require lib }

##
# A small templating engine.
class Template
  TOKEN = /
    <%(?<kind>[=#-])?   # opening tag
    (?<code>.*?)
    -?%>                # closing "tag"
  /mx
  ESCAPES = { '&' => '&amp;', '<' => '&lt;', '"' => '&quot;', "'" => '&#39;' }.freeze
  DEFAULTS = Hash.new { |h, k| h[k] = k.to_s.tr('_', ' ').capitalize }
  private_constant :ESCAPES
  Node = Data.define(:kind, :text) do
    def self.text(s) = new(kind: :text, text: s)
    def blank? = text.strip.empty?
  end
  autoload :Cache, 'template/cache'

  attr_writer :trim
  attr_accessor(:path, :line)

  def self.[](source, **opts) = new(source, **opts)

  def initialize(source, trim: false, path: nil)
    @source, @trim = source.dup, trim
    @path = path || caller_locations(1, 1).first&.path
    @line = 0
    @nodes = nil
    yield self if block_given?
  end

  def nodes
    @nodes ||= begin
      out = []
      pos = 0
      while (m = TOKEN.match(@source, pos))
        out << Node.text(@source[pos...m.begin(0)]) if m.begin(0) > pos
        out << Node.new(m[:kind] ? m[:kind].to_sym : :stmt, m[:code])
        pos = m.end(0)
      end
      out << Node.text(@source[pos..-1]) unless pos >= @source.size
      out.freeze
    end
  end

  def compile
    src = +"_o = +''\n"
    nodes.each do |n|
      src << case n.kind
             when :text then "_o << #{n.text.dump}\n"
             when :'=' then "_o << (#{n.code}).to_s\n"
             when :"#" then "\n" * n.text.count("\n")
             else "#{n.text}\n"
             end
    end
    src << '_o'
  end

  def escape(s) = s.to_s.gsub(/[&<>"']/) { |c| ESCAPES.fetch(c, c) }

  def render(ctx = nil, **locals, &)
    b = (ctx || Object.new).instance_eval { binding }
    locals.each { |k, v| b.local_variable_set(k, v) }
    eval(compile, b, *[@path, @line].compact)
  rescue SyntaxError, NameError => e
    raise e.class, "#{@path}:#{@line + (e.backtrace&.first.to_s[/:(\d+):/, 1] || 1).to_i}: #{e.message}", e.backtrace
  end

  def inspect
    "#<#{self.class.name}:0x#{(object_id << 1).to_s(16).rjust(16, '0')} @path=#{@path.inspect}>"
  end

  %i[text stmt].each do |kind|
    define_method("#{kind}?") { nodes.any? { |n| n.kind == kind } }
    define_method(:"each_#{kind}") do |&blk|
      nodes.select { _1.kind == kind }.each(&blk)
    end
  end
end

module Memoize
  def self.included(base) = base.extend(ClassMethods)

  module ClassMethods
    def memoize(name)
      original = instance_method name
      cache = {}
      define_method name do |*args, **kw, &blk|
        key = [self, args, kw].hash
        return cache[key] if cache.key? key
        cache[key] = original.bind_call(self, *args, **kw, &blk)
      end
      name
    end
  end
end

class Matrix2
  include Memoize, Enumerable
  def initialize(rows) ; @rows = rows ; end
  def each; return enum_for(:each) { @rows.size * @rows[0].size } unless block_given?; @rows.each { |r| r.each { |v| yield v } }; end
  def *(o) = self.class.new(@rows.map { |r| o.columns.map { |c| r.zip(c).sum { |a, b| a * b } } })
  def columns = @rows.transpose
  def -(other) self.class.new(@rows.each_with_index.map { |r, i| r.each_with_index.map { |v, j| v - other[i, j] } }) end
  def [](i, j = nil) j ? @rows[i][j] : @rows[i] end
  memoize def det = @rows[0][0] * @rows[1][1] - @rows[0][1] * @rows[1][0]
  def coerce(n) [self, n] end
  def to_proc = method(:[]).to_proc
  def =~(o) o == self end
  def %(o) = map { _1 % o }
end

def process(items, *, limit: 10)
end rescue nil if false

def fetch_all(urls, retries: 3, timeout: 5.0, on_error: ->(e) { warn e.full_message(highlight: false) })
  queue = Queue.new.tap { |q| urls.each { |u| q << u } }
  workers = Array.new([urls.size, 4].min) do
    Thread.new do
      until queue.empty?
        url = queue.pop(true) rescue break
        tries = 0
        begin
          tries += 1
          Net::HTTP.start(url.host, url.port, use_ssl: url.scheme == "https", open_timeout: timeout) do |http|
            res = http.get url.request_uri, { "User-Agent" => "x/#{VERSION}", 'Accept' => "*/*" }
            case res
            when Net::HTTPSuccess then yield url, res.body
            when Net::HTTPRedirection
              queue << URI.join(url, res["location"])
            else raise "HTTP #{res.code}"
            end
          end
        rescue Timeout::Error, SystemCallError => e
          sleep 0.1 * 2**tries and retry if tries < retries
          on_error.(e)
        end
      end
    end
  end
  workers.each(&:join)
  nil
end

a, b = b, a
first, *middle, last = [1, 2, 3, 4]
(q, r), s = 7.divmod(2), :x
h = Hash[*%w[a 1 b 2]]
h.each_pair.with_index { |(k, v), i| puts "#{i}: #{k}=#{v}" }
h.sort_by { |k, v| [-v.to_i, k] }.first(3).to_h => { **top }
total = h.values.map(&:to_i).reduce(0) do |acc, v|
  acc + v
end
puts "Total: %.2f (%d%%)" % [total, 100 * total / 3]
puts "#{total > 1 ? "many" : "one"} item#{'s' unless total == 1}"
printf "%-10s|%5d\n", "a", 1
puts "-" * 40, "=" * 40
puts [1, 2, 3].sum / 2.0
puts (1..3).map { |i| i ** 2 }.inspect
puts((1..3).each_slice(2).to_a.inspect)
print "Name: "; name = gets&.chomp
name = "you" if name.nil? || name.empty?
value = ENV.fetch("X") { "default" }
debug = ENV["DEBUG"] == "1" ? true : false
level = debug ? :debug : :info
size = (Integer(ARGV[0]) rescue nil) || 10
flag = !!value
neg = -size.abs
pct = size*100/3
ok = size.between?(1, 5) && !flag || neg < -3
mask = 0xff & ~0x0f | 1 << 3
x = size > 5 ?
  "big" :
  "small"
y = if x == "big" then 1
    elsif x == "small"
      2
    else 3 end
z = [*1..3, *"a".."c"]
w = [1, 2, 3][1..]
str = 'single \' quote' "double" \
      " continued"
long = "a very long string " +
       "in two parts"
sym = %s(a b)
re = %r{^/(\w+)/(\d+)$}i
puts $1, $2 if "/a/1" =~ re
if (m = re.match("/b/2")) && m[1] != "c"
  puts m.pre_match
end
unless x then puts 1 else puts 2 end
i = 0
i += 1 while i < 10
i -= 1 until i.zero?
begin
  i += 1
end while i < 3
loop do
  i += 1
  next if i.odd?
  break unless i < 10
end
1.step(10, 3) { |n| print n, " " }
10.downto(1).select(&:even?).each { print it }
catch(:done) do
  10.times { |j| 10.times { |k| throw :done, [j, k] if j * k > 20 } }
end
compose = method(:puts) << ->(v) { v * 2 } >> :to_s.to_proc
add = proc { |l, r = 1| l + r }
add.(1, 2) + add[1] + add.call(3)
curry = ->(l) { ->(m) { l + m } }
curry[1][2]
obj = Object.new
def obj.hello(name: "x", **) = "hi #{name}"
obj.singleton_class.class_eval do
  attr_accessor :foo
end
obj.foo = [1, 2,
           3]
obj.foo += [4]
obj.foo[0] ||= 5
obj&.foo&.first&.+ 1
obj.instance_variable_get :@foo
obj.send :hello, name: "y"
obj.public_send(:foo=, 1)
obj.then { |o| o.foo }.then { p it }
data = { user: { name: "A", roles: %i[admin dev], address: { city: "X" } } }
case data
in { user: { name: String => user_name, roles: [*, :admin, *] => roles, address: { city: } } } unless city.empty?
  puts "#{user_name} #{roles} #{city}"
in { user: nil } | { error: _ }
  puts "none"
end
result = case [1, [2, 3]]
         in Integer => n, [_, _] => rest if n > 0 then rest
         in [] then nil
         end
if data in { user: { name: /A/ } }
  puts "matched"
end
text = <<~EOS.gsub(/^\s+/, "").strip
  Dear #{user_name},
    You owe $#{'%.2f' % 12.5} "today".
  \tRegards
EOS
query = [<<~SQL.squish, 1, text]
  SELECT * FROM t WHERE id = ? -- comment #{"x"}
SQL
puts(<<-ONE, <<-"TWO", sep: ",")
  one
  ONE
  two #{1 + 1}
  TWO
usage = <<'EOS' if ARGV.include?("-h")
usage: #{not interpolated}
EOS
class Foo < (defined?(Bar) ? Bar : Object)
  class Error < StandardError; def message = "bad" end
  Baz = Struct.new :a, :b, keyword_init: true
  @count = 0
  @@all = []
  class << self; attr_reader :count; def reset! = @count = 0; end
  def self.create!(attrs = {}, &block) new(attrs, &block).tap(&:save!) end
  def initialize attrs = {}
    super()
    attrs.each do |k, v| instance_variable_set "@#{k}", v end
  end
  def [](k) = instance_variable_get(:"@#{k}")
  def each(&) = @items.each(&)
  def <<(x) (@items ||= []) << x; self end
  def !; false end
  def call(env) = [200, { "content-type" => "text/plain" }, ["ok"]]
  def to_str() name end
  def ===(o) o.is_a? self.class end
  public
  def nested = { a: [1, { b: 2 }], "c": -> { :d } }
  private attr_reader def_x = :x
  protected def z; end
  undef_method :z if method_defined? :z
end
use Rack::Static, urls: ["/css"], root: "public"
run ->(env) { [200, {}, [env["PATH_INFO"]]] }
get '/hello/:name' do |n|
  halt 404 unless params[:name]
  status 201; json hello: n, at: Time.now.to_i
end
configure :production, :test do set :logging, false end
gem "rails", "~> 7.1", ">= 7.1.2"
gem 'pg', require: false, group: %i[test development], platforms: :mri
group :test do gem "minitest" end
create_table :users, id: :uuid, force: true do |t|
  t.string :email, null: false, default: ""
  t.references :org, foreign_key: { on_delete: :cascade }
  t.index [:email, :org_id], unique: true, where: "deleted_at IS NULL"
end
User.where(active: true).where.not(role: nil).order(created_at: :desc).limit(10).pluck(:id, :email)
User.joins(:posts).group("users.id").having("COUNT(*) > ?", 5).each do |u| puts u.name end
link_to "Home", root_path, class: "nav #{'active' if current_page?(root_path)}", data: { turbo: false }
render json: { errors: user.errors }, status: :unprocessable_entity and return if user&.invalid?
respond_to do |format|
  format.html { redirect_to user, notice: "ok" }
  format.json { render :show, status: :created, location: user }
end
expect(subject).to receive(:call).with(hash_including(a: 1), anything).once { |x| x }
assert_raises(ArgumentError) { Integer "x" }
assert_in_delta 0.1 + 0.2, 0.3, 1e-9
at_exit { puts "bye" }
trap("INT") { exit! 1 }
fork do exec "ls", "-l" end if Process.respond_to? :fork
puts __method__.inspect, __FILE__, __LINE__, __dir__
puts [__FILE__, $0].uniq.size == 1 ? "main" : "lib"
ObjectSpace.each_object(Class).select { |k| k < Foo rescue false }
raise NotImplementedError, "#{self.class}##{__method__} not implemented" unless true
warn("x") if $VERBOSE; $stderr.puts "y" unless $DEBUG
a = [1, 2, 3]
  .map { |v| v + 1 }   # comment after
  # and between
  .reject(&:odd?)
b = a.size / 2 + a.size % 2 - a.size * -1
c = a [0] + b
d = a.first ? a.first / 2 : b /2
e = a.map do |v| v end.size
f = [a, b].map { |v|
  v
}.compact
g = foo(a, b) { |v| v } + 1
puts a.empty? ? "e" : "n", b
puts a.any? { |v| v > 1 } ? 1 : 2
puts a.include?(1) && !b.nil? ? "y" : "n"
puts({ a => b }.size)
puts [a, { b: 1 }, c: 2].size
=begin
block comment
=end
__END__
anything <<goes { here
