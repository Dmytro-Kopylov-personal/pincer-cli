class PincerCli < Formula
  desc "Terminal client for Lobsters, Hacker News, and custom RSS/Atom feeds"
  homepage "https://github.com/Dmytro-Kopylov-personal/pincer-cli"
  version "0.2.0"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/Dmytro-Kopylov-personal/pincer-cli/releases/download/v#{version}/pincer-cli-aarch64-apple-darwin.tar.gz"
      # Replace with the SHA256 from the v0.2.0 release asset before publishing to your tap
      sha256 "REPLACE_WITH_MACOS_ARM64_SHA256"
    else
      url "https://github.com/Dmytro-Kopylov-personal/pincer-cli/releases/download/v#{version}/pincer-cli-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_MACOS_X86_64_SHA256"
    end
  end

  on_linux do
    url "https://github.com/Dmytro-Kopylov-personal/pincer-cli/releases/download/v#{version}/pincer-cli-x86_64-unknown-linux-gnu.tar.gz"
    sha256 "REPLACE_WITH_LINUX_X86_64_SHA256"
  end

  def install
    bin.install "pincer-cli"
  end

  test do
    assert_match "pincer-cli #{version}", shell_output("#{bin}/pincer-cli --version")
  end
end
