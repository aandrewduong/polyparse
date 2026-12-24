RSpec.describe Shop::Order, type: :model do
  subject(:order) { described_class.new(attrs) }

  let(:attrs) { { status: :draft, items: [] } }
  let!(:user) { create :user, admin: true }

  before do
    allow(Mailer).to receive(:deliver).with(order, to: "a@b.c").and_return(true)
    stub_const "Foo::BAR", 1
  end

  it { is_expected.to be_valid }
  it("is ordered") { expect(order <=> order).to eq 0 }

  context "when paid" do
    it "raises" do
      expect { order.pay! }.to raise_error(Shop::Error, /al+ready/).and change { order.status }.from(:draft).to(:paid)
      expect(order.total).to be_within(0.1).of 5
      expect(order).not_to be_nil
      expect(response.body).to include "a", "b"
      assert_equal [1, 2], order.items.map(&:id), "wrong items"
      assert_equal({ "a" => 1 }, order.to_h)
    end
  end

  %w[a b].each do |name|
    it "handles #{name}" do
      get "/orders/#{name}", params: { q: name }, headers: { "X-Y" => "z" }
      expect(json[:data][0]["id"]).to eq name.to_sym
    end
  end
end

Rails.application.routes.draw do
  root to: "home#index"
  resources :orders, only: %i[index show] do
    member { post :pay }
    get :search, on: :collection
  end
  match "*path", to: "errors#missing", via: :all, constraints: ->(r) { r.format.html? }
end

namespace :db do
  desc "Load"
  task :load, [:file] => [:environment, "tmp/x"] do |t, args|
    args.with_defaults(file: "db.sql")
    sh "psql -f #{args.file}" do |ok, res|
      fail "exit #{res.exitstatus}" unless ok
    end
  end
  task default: %w[load]
end

Gem::Specification.new do |s|
  s.name        = "x"
  s.files       = Dir["lib/**/*.rb"] + `git ls-files -z`.split("\x0").reject { |f| f.match(%r{^(test|spec)/}) }
  s.add_dependency "rack", ">= 2", "< 4"
  s.required_ruby_version = ">= 3.0"
end
