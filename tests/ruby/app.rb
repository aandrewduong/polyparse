# frozen_string_literal: true

require "json"
require_relative "support/helpers"

module Shop
  Error = Class.new(StandardError)
  class NotFound < Error
    def initialize(msg = "not found", code: 404, **rest)
      super(msg)
      @code = code
      @rest = rest
    end
    attr_reader :code, :rest
  end

  LIMITS = {
    small: 1..10,
    "medium" => (11...50),
    :large => 50..,
    "odd key": nil,
  }.freeze

  Point = Struct.new(:x, :y) do
    def +(other) = Point.new(x + other.x, y + other.y)
    def -@ = Point.new(-x, -y)
    def [](i) = i.zero? ? x : y
    def to_s; "(#{x}, #{y})"; end
    def coerce(n)
      [Point.new(n, n), self]
    end
  end

  class Order < ApplicationRecord
    include Comparable
    extend Enumerable

    belongs_to :customer, class_name: "Shop::Customer", optional: true
    has_many :items, -> { order(:position) }, dependent: :destroy
    has_many :tags, ->(o) { where(kind: o.kind).limit 5 }, through: :taggings
    validates :email, presence: true, format: { with: /\A[^@\s]+@[^@\s]+\z/i, message: "is invalid" }
    validate :check_total, if: -> { total? && !draft? }, on: %i[create update]
    before_save { |r| r.name = r.name.strip }
    scope :recent, -> { where("created_at > ?", 1.week.ago) }
    enum :status, { draft: 0, paid: 1 }, prefix: true

    class << self
      attr_accessor :registry

      def import(path, sep: ",", &block)
        return to_enum(__method__, path, sep: sep) unless block_given?

        File.open(path, "r:utf-8") do |f|
          f.each_line.with_index(1) do |line, no|
            next if line =~ /^\s*(#|$)/
            fields = line.chomp.split(sep).map(&:strip)
            yield no, *fields
          rescue ArgumentError => e
            warn "#{path}:#{no}: #{e.message}"
            raise unless e.message.include? "byte sequence"
          ensure
            registry&.tick
          end
        end
      end

      private

      def helper(...) = new(...)
    end

    def total(tax: 0.2, rounding: nil)
      sum = items.sum { |i| i.price * i.quantity }
      sum += sum * tax if tax.positive?
      sum -= discount || 0
      rounding ? sum.round(rounding) : sum
    end

    def <=>(other)
      created_at <=> other.created_at
    end

    def ==(other)
      other.is_a?(Order) && id == other.id
    end
    alias eql? ==
    alias_method :size, :count

    def total=(value)
      @total = Integer(value, exception: false) or raise ArgumentError, "bad total: #{value.inspect}"
    end

    def paid? = status == :paid
    def pay! = update!(status: :paid, paid_at: Time.now)

    def describe
      case status
      when :draft, nil then "draft"
      when :paid
        "paid"
      when *CLOSED, ->(s) { s.to_s.start_with?("x") }
        "closed"
      else
        "unknown (#{status})"
      end
    end

    def route(request)
      expected = 1
      case request
      in { method: "GET", path: %r{\A/orders/(\d+)\z} => path }
        show path[/\d+/].to_i
      in { method: "POST", body: { items: [first, *] => items, **nil } } if items.size < 100
        create(first, items)
      in [Integer | Float => a, String, *rest] unless rest.empty?
        a
      in Point(x: 0.. => px, y:)
        px + y
      in ^expected | nil
        nil
      in []
        :empty
      end
    end

    private def secret = "s3cr3t"

    protected

    def retrying(times: 3)
      attempts ||= 0
      yield
    rescue Net::OpenTimeout, *EXTRA => error
      attempts += 1
      retry if attempts < times
      raise Error.new("gave up after #{attempts}"), cause: error
    else
      true
    ensure
      log "done" unless $quiet
    end

    def method_missing(name, *args, &blk)
      if name.to_s =~ /\Afind_by_(?<field>\w+)\z/ && respond_to?($~[:field])
        find_by($~[:field] => args.first)
      elsif name.end_with?("=") then instance_variable_set(:"@#{name.to_s.chomp('=')}", args[0])
      else super
      end
    end

    def respond_to_missing?(name, priv = false) = name.to_s.start_with?("find_by_") || super
  end
end

if __FILE__ == $0
  options = { verbose: false }
  OptionParser.new do |opts|
    opts.banner = "Usage: #{$PROGRAM_NAME} [options]"
    opts.on("-v", "--[no-]verbose", "Run verbosely") { |v| options[:verbose] = v }
    opts.on "-nNAME", "--name=NAME" do |n| options[:name] = n end
  end.parse!(ARGV)

  puts JSON.pretty_generate(options) if options[:verbose]
  exit 1 if ARGV.empty? and not $stdin.tty?
  begin
    data = JSON.parse(ARGF.read, symbolize_names: true)
  rescue JSON::ParserError => e
    abort "invalid: #{e}"
  end
  data => { orders: [{ id: Integer => id }, *], total: }
  puts "first #{id}, total #{total}" if data in { orders: Array }
end
