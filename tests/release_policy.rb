require_relative "../scripts/release_host"
require_relative "../scripts/verify_release"

def rejects(error)
  begin
    yield
  rescue RuntimeError => e
    raise unless e.message.include?(error)
    return
  end
  raise "expected rejection: #{error}"
end

newer!("0.2.10", 2010, "0.2.9", 2009)
rejects("version must increase") { newer!("0.2.2",2011,"0.2.9",2009) }
rejects("sequence must increase") { newer!("0.2.10",2009,"0.2.9",2009) }
rev = "a" * 40
check = WbotRelease.new(rev,"0.2.10","2010")
rejects("wrong version") { check.candidate!({"release_id"=>"0.2.10","sequence"=>2009}) }
Dir.mktmpdir do |dir|
  archive = "wechat-mcp-0.2.10-macos-x86_64.tar.gz"
  path = File.join(dir,archive)
  File.write(path,"bad")
  m = {"release_id"=>"0.2.10", "sequence"=>2010, "channel"=>"stable", "target"=>{"arch"=>"x86_64"},
       "release_notes"=>"Wbot 0.2.10 (2010) main@#{rev}", "components"=>[],
       "artifact"=>{"filename"=>archive,"size_bytes"=>3,"sha256"=>Digest::SHA256.file(path).hexdigest}}
  File.write(File.join(dir,"manifest.json"),JSON.generate(m))
  args = ["0.2.10","2010","stable","x86_64"]
  rejects("source mismatch") { verify_release(dir,"b"*40,*args) }
  rejects("missing component") { verify_release(dir,rev,*args) }
  File.write(path,"old")
  rejects("digest mismatch") { verify_release(dir,rev,*args) }
end

# Keep all install checks in a throwaway home. No external process, SSH, or real feed.
class FixtureRelease < WbotRelease
  attr_reader :installs
  def initialize(rev)
    super(rev, "0.2.10", "2010")
    @installs = 0
    @base = File.expand_path("~/.wechat-rpa")
    @stage = File.join(@base, "pending-#{rev}-2010")
    @feed = File.join(@base, "feed")
    FileUtils.mkdir_p([@stage,@feed])
    File.write(File.join(@feed,"old"), "old release")
    name = "wechat-mcp-0.2.10-macos-x86_64.tar.gz"
    File.write(File.join(@stage,name),"artifact")
    m = {release_id:@version,sequence:@seq,channel:"stable",release_notes:"Wbot #{@version} (#{@seq}) main@#{@rev}",
         artifact:{filename:name,sha256:Digest::SHA256.hexdigest("artifact")}}
    File.write(File.join(@stage,"envelope.json"),JSON.generate(manifest:m))
    [File.join(@state,"history/history.sqlite3"),File.expand_path("~/Library/Application Support/message-gateway/service.sqlite3")].each do |db|
      FileUtils.mkdir_p(File.dirname(db))
      File.write(db, "")
    end
  end

  def run(*args)
    raise "unexpected command" unless args.first == "sqlite3"
    "ok"
  end

  def preflight
    @trusted = "fixture"
  end

  def feature_snapshot
    []
  end

  def control(*)
    {"candidate"=>{"release_id"=>@version,"sequence"=>@seq},"status"=>"available",
     "manifest_sha256"=>"verified","verification"=>{"publisher_verified"=>true}}
  end

  def updater(action,*)
    return {"status"=>"verified","manifest_sha256"=>"verified"} if action == "check"
    @installs += 1 if action == "install"
    {"release_id"=>@version,"sequence"=>@seq,"status"=>"downloaded","manifest_sha256"=>"different"}
  end

  def exercise
    digest = Digest::SHA256.file(File.join(@stage,"envelope.json")).hexdigest
    rejects("envelope changed") { publish("wrong") }
    rejects("receipt mismatch") { publish(digest) }
    raise "replaced working feed" unless File.read(File.join(@feed,"old")) == "old release"
    raise "installed mismatched candidate" unless installs.zero?
  end
end

Dir.mktmpdir do |dir|
  original = ENV["HOME"]
  begin
    ENV["HOME"] = dir
    FixtureRelease.new(rev).exercise
  ensure
    ENV["HOME"] = original
  end
end

# Exercise the real manifest reader without compiling or publishing software.
if RUBY_PLATFORM.include?("darwin")
  Dir.mktmpdir do |dir|
    paths = %w[wechat-mcp wechat-updater wechat_ocr wechat_click desktop_helper wechat_window
               wechat_bubbles wechat_runtime wechat_overlay wechat_bot_worker wechat_copilot].map { |n| "bin/#{n}" }
    paths << "Apps/Wbot.app/Contents/MacOS/wechat-cs-host"
    plist = "Apps/Wbot.app/Contents/Info.plist"
    contents = paths.to_h { |path| [path, [0xfeedfacf,0x01000007].pack("V2")] }
    contents[plist] = JSON.generate(CFBundleShortVersionString:"0.2.10", CFBundleVersion:"2010", WbotSourceRevision:rev)
    name = "wechat-mcp-0.2.10-macos-x86_64.tar.gz"
    file = File.join(dir,name)
    generate = lambda do
      parts = []
      Zlib::GzipWriter.open(file) do |gz|
        Gem::Package::TarWriter.new(gz) do |tar|
          contents.each do |path, bytes|
            mode = path == plist ? 0644 : 0755
            tar.add_file_simple(path,mode,bytes.bytesize) { |f| f.write(bytes) }
            parts << {path:path,kind:path == plist ? "regular_file" : "executable",file_mode:mode,
                      size_bytes:bytes.bytesize,sha256:Digest::SHA256.hexdigest(bytes)}
          end
        end
      end
      m = {release_id:"0.2.10",sequence:2010,channel:"stable",target:{arch:"x86_64"},
           release_notes:"Wbot 0.2.10 (2010) main@#{rev}", components:parts,
           artifact:{filename:name,size_bytes:File.size(file),sha256:Digest::SHA256.file(file).hexdigest}}
      File.write(File.join(dir,"manifest.json"),JSON.generate(m))
      verify_release(dir,rev,"0.2.10","2010","stable","x86_64")
    end
    generate.call
    contents[plist].sub!(rev,"b"*40)
    rejects("bad Info.plist") { generate.call }
    contents["bin/wechat_copilot"] = [0xfeedfacf,0x0100000c].pack("V2")
    rejects("wrong architecture") { generate.call }
  end
end
