# version and sha256 are rewritten by .github/workflows/release.yml on every release.
cask "glint" do
  version "0.1.3"
  sha256 "eea456398aa08c0643ac48553eb2f9f3d07365f1547611a713f2530bc46a7671"

  url "https://github.com/thevrus/glint/releases/download/v#{version}/Glint_#{version}_universal.dmg"
  name "Glint"
  desc "Menu bar control for Logitech Litra lights"
  homepage "https://github.com/thevrus/glint"

  auto_updates true
  depends_on macos: :sonoma

  app "Glint.app"

  # The app is not notarized yet, so Gatekeeper would refuse to open the quarantined copy.
  postflight_steps do
    run "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "{{appdir}}/Glint.app"]
  end

  zap trash: "~/Library/Application Support/dev.glint.desktop"
end
