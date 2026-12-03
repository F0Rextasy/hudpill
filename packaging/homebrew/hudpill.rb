class Hudpill < Formula
  desc "Ultra-lightweight native Rust HUD for parallel coding agents"
  homepage "https://github.com/F0Rextasy/hudpill"
  version "0.3.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/F0Rextasy/hudpill/releases/download/v0.3.0/hudpill-v0.3.0-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256_AARCH64_APPLE_DARWIN"
    end
    on_intel do
      url "https://github.com/F0Rextasy/hudpill/releases/download/v0.3.0/hudpill-v0.3.0-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256_X86_64_APPLE_DARWIN"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/F0Rextasy/hudpill/releases/download/v0.3.0/hudpill-v0.3.0-x86_64-unknown-linux-musl.tar.gz"
      sha256 "REPLACE_WITH_SHA256_X86_64_UNKNOWN_LINUX_MUSL"
    end
  end

  def install
    bin.install "hudpill"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/hudpill --version")
  end
end
