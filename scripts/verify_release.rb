# Validate the actual archive before it leaves the build machine.
require "digest"
require "json"
require "open3"
require "rubygems/package"
require "zlib"

def verify_release(dir, revision, version, sequence, channel, arch)
  manifest = JSON.parse(File.read(File.join(dir, "manifest.json")))
  expected = [version, Integer(sequence), channel, arch, "Wbot #{version} (#{sequence}) main@#{revision}"]
  actual = manifest.values_at("release_id", "sequence", "channel") +
           [manifest.dig("target", "arch"), manifest["release_notes"]]
  raise "version or source mismatch" unless actual == expected
  raise "invalid revision" unless revision.match?(/\A[0-9a-f]{40}\z/)
  archive = manifest.fetch("artifact")
  name = "wechat-mcp-#{version}-macos-#{arch}.tar.gz"
  raise "artifact name mismatch" unless archive["filename"] == name
  path = File.join(dir, name)
  unless File.size(path) == archive["size_bytes"] && Digest::SHA256.file(path).hexdigest == archive["sha256"]
    raise "archive digest mismatch"
  end
  required = %w[wechat-mcp wechat-updater wechat_ocr wechat_click desktop_helper wechat_window
                wechat_bubbles wechat_runtime wechat_overlay wechat_bot_worker wechat_copilot].map { |n| "bin/#{n}" }
  required << "Apps/Wbot.app/Contents/MacOS/wechat-cs-host"
  plist = "Apps/Wbot.app/Contents/Info.plist"
  components = manifest.fetch("components")
  files = components.to_h { |item| [item.fetch("path"), item] }
  raise "duplicate manifest path" unless files.size == components.size
  raise "missing component" unless ((required + [plist]) - files.keys).empty?
  Zlib::GzipReader.open(path) do |gz|
    Gem::Package::TarReader.new(gz) do |tar|
      tar.each do |entry|
        file = entry.full_name
        raise "unsafe path" if file.start_with?("/") || file.split("/").include?("..")
        next if entry.directory?
        item = files.delete(file)
        raise "unexpected component #{file}" unless entry.file? && item
        body = entry.read
        unless item["size_bytes"] == body.bytesize && item["sha256"] == Digest::SHA256.hexdigest(body) &&
               item["file_mode"] == (entry.header.mode & 0o777)
          raise "component mismatch #{file}"
        end
        if required.include?(file)
          raise "not executable #{file}" unless item["kind"] == "executable" && item["file_mode"] == 0o755
          # Thin Mach-O 64, little-endian.
          cpu = {"arm64" => 0x0100000c, "x86_64" => 0x01000007}.fetch(arch)
          raise "wrong architecture #{file}" unless body.unpack("V2") == [0xfeedfacf, cpu]
        elsif file == plist
          values, status = Open3.capture2("plutil", "-convert", "json", "-o", "-", "-", stdin_data: body)
          raise "bad Info.plist" unless status.success? &&
            JSON.parse(values).values_at("CFBundleShortVersionString", "CFBundleVersion", "WbotSourceRevision") == [version, sequence, revision]
        end
      end
    end
  end
  raise "missing files #{files.keys}" unless files.empty?
  env = File.join(dir, "envelope.json")
  if File.exist?(env)
    raise "signed manifest mismatch" unless JSON.parse(File.read(env)).fetch("manifest") == manifest
  end
  puts "Verified #{components.size} components for #{version} (#{sequence}) #{revision}"
end

verify_release(*ARGV) if $PROGRAM_NAME == __FILE__
