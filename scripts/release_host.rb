# Runs on the dedicated Intel Mac. Never alters trust roots, current_release,
# accepted sequence, or installed binaries. Only the Wbot updater installs.
require "json"
require "digest"
require "open3"
require "fileutils"
require "tmpdir"
require "rubygems/version"

def read_json(path)
  JSON.parse(File.read(path))
end

def run(*cmd)
  out, err, status = Open3.capture3(*cmd)
  raise "#{File.basename(cmd.first)} #{cmd[1]} failed (#{status.exitstatus}) #{err.lines.first.to_s[0,120]}" unless status.success?
  out.strip
end

def newer!(version, sequence, baseline, highest)
  valid = /\A(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\z/
  raise "invalid version" unless [version, baseline].all? { |v| valid.match?(v) }
  raise "release version must increase beyond #{baseline}" unless Gem::Version.new(version) > Gem::Version.new(baseline)
  raise "sequence must increase beyond #{highest}" unless sequence > highest
end

class WbotRelease
  def initialize(revision, version, sequence)
    raise "bad arguments" unless revision.match?(/\A[a-f0-9]{40}\z/) && sequence.match?(/\A[1-9][0-9]{0,14}\z/)
    @rev, @version, @seq = revision, version, Integer(sequence)
    @base = File.expand_path("~/.wechat-rpa")
    @state = File.expand_path("~/Library/Application Support/WeChatRPABot/state")
    @config = File.expand_path("~/.WeChatRPABot/config.json")
    @app = File.expand_path("~/Applications/Wbot.app")
    @feed = File.join(@base, "feed")
    @core = File.join(@base, "bin/wechat-mcp")
    @updater = File.join(@base, "bin/wechat-updater")
    @stage = File.join(@base, "pending-#{@rev}-#{@seq}")
  end

  def updater(action, *more)
    JSON.parse(run(@updater, action, "--config", @config, *more))
  end

  def control(action, *more)
    JSON.parse(run(@core, "control", action, "--config", @config, *more))
  end

  def preflight
    raise "wrong target" unless run("uname", "-m") == "x86_64"
    config = read_json(@config).fetch("updater")
    raise "not the configured local feed" unless config.dig("source","kind") == "local" &&
      config.dig("source","directory") == @feed && File.directory?(@feed) && !File.symlink?(@feed)
    @trusted = config.fetch("trusted_keys")
    info = updater("status")
    raise "updater busy" unless info["status"] == "idle" && info["maintenance_active"] == false
    current = info.fetch("current_release")
    newer!(@version, @seq, current.fetch("release_id"), [info.fetch("highest_accepted_sequence"), current.fetch("sequence")].max)
    old = read_json(File.join(@feed,"envelope.json")).fetch("manifest")
    newer!(@version, @seq, old.fetch("release_id"), old.fetch("sequence"))
    raise "pending release or damaged baseline" unless control("update-check")["status"] == "already_installed"
    puts "Baseline #{current['release_id']} (#{current['sequence']})"
  end

  def candidate!(data)
    raise "wrong version" unless data.values_at("release_id","sequence") == [@version,@seq]
  end

  def publish(digest)
    File.open(File.join(@base, "publish.lock"), File::RDWR | File::CREAT, 0600) do |lock|
      raise "another publisher is active" unless lock.flock(File::LOCK_EX | File::LOCK_NB)
      preflight
      envelope = File.join(@stage, "envelope.json")
      raise "envelope changed" unless Digest::SHA256.file(envelope).hexdigest == digest
      m = read_json(envelope).fetch("manifest")
      candidate!(m)
      raise "source mismatch" unless m["release_notes"] == "Wbot #{@version} (#{@seq}) main@#{@rev}" && m["channel"] == "stable"
      filename = "wechat-mcp-#{@version}-macos-x86_64.tar.gz"
      raise "unexpected package" unless Dir.children(@stage).sort == ["envelope.json",filename] &&
        m.dig("artifact","filename") == filename &&
        Digest::SHA256.file(File.join(@stage,filename)).hexdigest == m.dig("artifact","sha256")
      verified = updater("check","--manifest",envelope,"--trusted-keys",@trusted)
      raise "untrusted publisher" unless verified["status"] == "verified"
      @manifest = verified.fetch("manifest_sha256")
      before = feature_snapshot
      backup = Dir.mktmpdir("before-#{@seq}-", @base)
      puts "Backup #{backup}"
      [File.join(@state,"history/history.sqlite3"),File.expand_path("~/Library/Application Support/message-gateway/service.sqlite3")].each do |db|
        raise "database unavailable" unless File.file?(db)
        copy = File.join(backup,File.basename(db))
        run("sqlite3","-readonly",db,".backup '#{copy}'")
        raise "backup check failed" unless run("sqlite3","-readonly",copy,"PRAGMA quick_check") == "ok"
      end
      preflight
      previous = File.join(backup, "feed")
      File.rename(@feed,previous)
      begin
        File.rename(@stage,@feed)
        check = control("update-check")
        candidate!(check.fetch("candidate"))
        raise "check failed" unless check["status"] == "available" && check.dig("verification","publisher_verified") &&
          check["manifest_sha256"] == @manifest
        receipt = updater("download")
        candidate!(receipt)
        raise "receipt mismatch" unless receipt["status"] == "downloaded" && receipt["manifest_sha256"] == @manifest
      rescue StandardError
        File.rename(@feed,@stage) if File.directory?(@feed)
        File.rename(previous,@feed)
        raise
      end
      # After install starts, the updater exclusively owns recovery and rollback.
      installed = updater("install","--candidate",receipt.fetch("candidate_id"))
      candidate!(installed)
      raise "not committed" unless installed["status"] == "committed"
      verify_install(before)
    end
  end

  def feature_snapshot
    account = read_json(File.join(@state,"current-account.json")).fetch("account_id")
    bindings = read_json(File.join(@state,"brain-bindings.json")).fetch("accounts")
    role = bindings.find { |a| a["account_id"] == account }.fetch("active").fetch("default").fetch("role_id")
    args = ["--request-json",JSON.generate(account_id:account, role_id:role)]
    friends = control("brain-memory-friends",*args).fetch("data").fetch("friends")
    raise "memory fields missing" unless friends.all? { |f| f.key?("recent") && f.key?("search_names") }
    setup = control("brain-learning-status",*args).fetch("data").fetch("setup")
    raise "role mismatch" unless setup.values_at("account_id","role_id") == [account,role]
    [account,role,setup.fetch("style_enabled"),setup.fetch("auto_habits"),setup.fetch("active_version"),friends.size]
  end

  def verify_install(before)
    deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + 60
    loop do
      begin
        health = read_json(File.join(@state,"health.json"))
        break if health["state"] == "watching" && run("ps","-p",Integer(health.fetch("pid")).to_s,"-o","comm=") == @core
      rescue Errno::ENOENT, RuntimeError, JSON::ParserError, KeyError
        # Startup can briefly precede health.json or its process.
      end
      raise "watching state timeout" if Process.clock_gettime(Process::CLOCK_MONOTONIC) >= deadline
      sleep 2
    end
    2.times do |pass|
      sleep 15 if pass == 1
      status = updater("status")
      record = status.fetch("current_release")
      layout = read_json(File.join(@state,"current_deploy_layout.json"))
      raise "transaction mismatch" unless layout.fetch("tx_id") == record.fetch("tx_id")
      [layout,record].each do |r|
        candidate!(r)
        raise "manifest mismatch" unless r["manifest_digest"] == @manifest
      end
      check = control("update-check")
      raise "unexpected update status" unless status["highest_accepted_sequence"] == @seq &&
        check["status"] == "already_installed" && check["manifest_sha256"] == @manifest
      raise "wrong core" unless run(@core,"--build-revision") == @rev
      plist = File.join(@app,"Contents/Info.plist")
      {"CFBundleVersion"=>@seq.to_s,"CFBundleShortVersionString"=>@version,"WbotSourceRevision"=>@rev}.each do |k,v|
        raise "wrong app version" unless run("/usr/libexec/PlistBuddy","-c","Print :#{k}",plist) == v
      end
      roots = {"app"=>@app, "bin"=>File.join(@base,"bin")}
      paths = layout.fetch("components").map { |c| [c.fetch("target"),c.fetch("path")] }
      required = %w[wechat-mcp wechat-updater wechat_copilot wechat_bot_worker].map { |name| ["bin",name] }
      required << ["app","Contents/MacOS/wechat-cs-host"]
      raise "missing installed components" unless (required - paths).empty?
      layout.fetch("components").each do |c|
        path = File.join(roots.fetch(c.fetch("target")),c.fetch("path"))
        raise "hash mismatch #{path}" unless Digest::SHA256.file(path).hexdigest == c.fetch("sha256")
      end
      [@app,@core,@updater,File.join(@base,"bin/wechat_copilot")].each { |path| run("codesign","--verify","--strict",path) }
      run(File.join(@base,"bin/wechat_copilot"),"--self-test")
      health = read_json(File.join(@state,"health.json"))
      raise "core not watching" unless health["state"] == "watching" && run("ps","-p",Integer(health.fetch("pid")).to_s,"-o","comm=") == @core
      after = feature_snapshot
      raise "memory or learning changed" unless after.first(5) == before.first(5) && after.last >= before.last
      puts "Verified #{@version} (#{@seq}) #{@rev} #{@manifest}, pass #{pass+1}"
    end
  end
end

if $PROGRAM_NAME == __FILE__
  action, revision, version, sequence, digest = ARGV
  release = WbotRelease.new(revision, version, sequence)
  case action
  when "check" then release.preflight
  when "publish" then release.publish(digest)
  else raise "unknown action"
  end
end
