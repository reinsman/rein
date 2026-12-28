"""Local-only acceptance helpers. No package installation or persistent grants."""
import os
from pathlib import Path
import shutil


def installed(command):
    path = shutil.which(command)
    if not path:
        print(f"SKIP missing executable: {Path(command).name}", flush=True)
        return None
    if Path(path).name in {"npx", "npm", "pnpm", "yarn", "bunx"}:
        raise ValueError("Provide the installed ACP executable, not a package runner")
    return os.path.abspath(path)


def once_option(options):
    for option in options:
        if option.get("kind") == "allow_once":
            value = option.get("optionId") or option.get("option_id")
            if value:
                return value
    raise RuntimeError("No allow_once option, refusing to grant persistent permissions")
