export function macRelease(releases) {
  for (const { tag_name: tag, assets, published_at: date, draft } of releases) {
    if (draft || !date || !/^v\d+\.\d+\.\d+(-beta\.\d+)?$/.test(tag)) continue;
    const name = `Rein-${tag.slice(1)}-macos-arm64.dmg`;
    if (assets.some(asset => asset.name === name && asset.state === "uploaded")) {
      return {
        tag, date: date.slice(0, 10), beta: tag.includes("-beta."),
        url: `https://github.com/reinsman/rein/releases/download/${tag}/${name}`,
      };
    }
  }
}
