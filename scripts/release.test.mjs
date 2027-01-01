import { test } from "node:test";
import assert from "node:assert/strict";
import { macRelease } from "../website/release.mjs";

function release(version) {
  return {
    tag_name: "v" + version,
    published_at: "2027-01-02T00:00:00Z",
    assets: [{ name: `Rein-${version}-macos-arm64.dmg`, state: "uploaded" }],
  };
}

test("skip drafts and incomplete uploads, include published betas", () => {
  const pending = release("1.1.0");
  pending.assets[0].state = "open";
  const selected = macRelease([
    { ...release("1.2.0"), draft: true }, pending,
    release("1.1.0-beta.2"), release("1.0.0"),
  ]);
  assert.equal(selected.beta, true);
  assert.equal(selected.date, "2027-01-02");
  assert.equal(selected.url, "https://github.com/reinsman/rein/releases/download/v1.1.0-beta.2/Rein-1.1.0-beta.2-macos-arm64.dmg");
});

test("stable releases and missing arm64 assets", () => {
  assert.equal(macRelease([release("1.0.0")]).beta, false);
  assert.equal(macRelease([{ ...release("1.0.0"), assets: [] }]), undefined);
});
