# Times Prism on a folder, without building Ruby objects. See run.js.
require 'json'
require 'prism'

folder, seconds = ARGV
sources, rejected = Dir.children(folder).map { |f| File.read(File.join(folder, f), encoding: 'UTF-8') }.partition { |s| Prism.parse_success?(s) }
now = -> { Process.clock_gettime(Process::CLOCK_MONOTONIC) }
best, passes = Float::INFINITY, 0
finish = now.call + seconds.to_f
while now.call < finish
  start = now.call
  sources.each { |s| Prism.parse_success?(s) }
  best = [best, now.call - start].min
  passes += 1
end
megabytes = sources.sum(&:bytesize) / 1e6
puts JSON.generate(mb: megabytes, speed: megabytes / best, passes: passes, rejected: rejected.size)
