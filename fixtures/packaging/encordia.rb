class Encordia < Formula
  desc "Observe, launch and chain your coding-agent sessions"
  homepage "https://github.com/grousseldev/encordia"
  version "1.2.3"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    on_arm do
      url "https://github.com/grousseldev/encordia/releases/download/v1.2.3/encordia-v1.2.3-aarch64-apple-darwin.tar.gz"
      sha256 "5b9a1989eebd014eadb848ac9e38db79ef189c1dfa5529c892d3d3417d22c5c9"
    end
    on_intel do
      url "https://github.com/grousseldev/encordia/releases/download/v1.2.3/encordia-v1.2.3-x86_64-apple-darwin.tar.gz"
      sha256 "211796ce3c7ad12e61e842d0382bcfaf3256bf2aee2c793d61eec93ce1b75505"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/grousseldev/encordia/releases/download/v1.2.3/encordia-v1.2.3-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "2f196cba8994387fc5f0c584c5958e1e4ed679b326ce3e9e81334f300f89887e"
    end
    on_intel do
      url "https://github.com/grousseldev/encordia/releases/download/v1.2.3/encordia-v1.2.3-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "585743dc00fe7b9d70fd473940c5f4d67d48464b71dcd54cd066605860838992"
    end
  end

  def install
    bin.install "encordia"
  end

  def caveats
    <<~EOS
      Encordia reads the sessions of the coding agents you install separately
      (Claude Code, oh-my-pi, OpenCode, Copilot CLI). git is recommended.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/encordia --version")
  end
end
