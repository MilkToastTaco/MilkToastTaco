import importlib.metadata as importlib_metadata
import os
import re
import subprocess
import sys
import time
from pathlib import Path

# ---------------------------------------------------------------------------
# Base directory - needed for launcher selection
# ---------------------------------------------------------------------------
BASE_DIR = Path(__file__).resolve().parent

# ---------------------------------------------------------------------------
# Launcher selection: check for --old flag to use old Python launcher,
# otherwise launch the new rust-based launcher by default.
# ---------------------------------------------------------------------------

def _should_use_old_launcher() -> bool:
    """Check if --old flag is present to use the old Python launcher."""
    return "--old" in sys.argv

def _launch_rust_launcher() -> None:
    """Launch the new rust-based launcher from launcher/ directory."""
    launcher_dir = BASE_DIR / "launcher"
    
    # Try to find the built executable
    # Check debug build first (most common during development)
    debug_exe = launcher_dir / "target" / "debug" / "mtt_launcher.exe"
    release_exe = launcher_dir / "target" / "release" / "mtt_launcher.exe"
    
    launcher_exe = None
    if debug_exe.exists():
        launcher_exe = debug_exe
    elif release_exe.exists():
        launcher_exe = release_exe
    
    if launcher_exe is None:
        print("[MTT] Rust launcher not built yet.")
        print("[MTT] Building rust launcher...")
        try:
            subprocess.run(["cargo", "build", "--manifest-path", str(launcher_dir / "Cargo.toml")], check=True)
            debug_exe = launcher_dir / "target" / "debug" / "mtt_launcher.exe"
            if debug_exe.exists():
                launcher_exe = debug_exe
            else:
                print("[MTT] ERROR: Failed to build rust launcher")
                sys.exit(1)
        except subprocess.CalledProcessError:
            print("[MTT] ERROR: Failed to build rust launcher")
            print("[MTT] Make sure Rust/Cargo is installed")
            sys.exit(1)
        except FileNotFoundError:
            print("[MTT] ERROR: Cargo not found. Install Rust from https://rustup.rs")
            sys.exit(1)
    
    print("[MTT] Launching rust-based launcher...")
    try:
        # Use CREATE_NEW_PROCESS_GROUP on Windows to avoid Ctrl+C propagation
        if os.name == "nt":
            subprocess.Popen([str(launcher_exe)], creationflags=subprocess.CREATE_NEW_PROCESS_GROUP)
        else:
            subprocess.Popen([str(launcher_exe)])
        sys.exit(0)
    except Exception as exc:
        print(f"[MTT] ERROR: Failed to launch rust launcher: {exc}")
        sys.exit(1)

# Check for --old flag and launch appropriate launcher
if not _should_use_old_launcher():
    _launch_rust_launcher()

# ---------------------------------------------------------------------------
# Self-bootstrap: make sure a fresh checkout with only Python installed can
# still run `python main.py` by auto-installing requirements.txt first.
#
# This block must stay stdlib-only (no rich/questionary imports here) because
# those third-party packages are exactly what we may need to install.
# ---------------------------------------------------------------------------

REQUIREMENTS_FILE = BASE_DIR / "requirements.txt"

# Used only if requirements.txt is missing (e.g. partial download).
# Kept in sync with requirements.txt (pinned lockfile); abstract floors live
# in pyproject.toml [project.optional-dependencies].
_FALLBACK_REQUIREMENTS = [
    "questionary==2.1.1",
    "rich==15.0.0",
    "pygame==2.6.1",
    "pywebview==6.2.1",
    "PyQt6==6.11.0",
    "pyqt6_sip==13.12.0",
    "panda3d==1.10.16",
    "dearpygui==2.3.1",
    "noise==1.2.2",
    "textual==8.2.8",
]


def _parse_requirement_lines(path: Path) -> list[str]:
    """Read requirements.txt and return clean requirement strings."""
    try:
        text = path.read_text(encoding="utf-8")
    except OSError:
        return list(_FALLBACK_REQUIREMENTS)
    reqs: list[str] = []
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#") or line.startswith("-"):
            continue
        # Strip inline comments ("pkg==1.0  # comment").
        if " #" in line:
            line = line.split(" #", 1)[0].strip()
        if line:
            reqs.append(line)
    return reqs if reqs else list(_FALLBACK_REQUIREMENTS)


def _dist_name_and_pinned_version(req: str) -> tuple[str, str | None]:
    """Split 'name[extras]==1.2.3; marker' into ('name', '1.2.3')."""
    # Drop environment markers first.
    req = req.split(";", 1)[0].strip()
    # Drop extras: 'name[extra]==1.0' -> 'name==1.0'.
    req = re.sub(r"\[[^\]]*\]", "", req).strip()
    match = re.split(r"(==|===|>=|<=|~=|!=|>|<)", req, maxsplit=1)
    name = match[0].strip()
    pinned: str | None = None
    if len(match) == 3 and match[1] in ("==", "==="):
        pinned = match[2].strip().split(",")[0].strip().split()[0]
    return name, pinned


def _find_missing_requirements(reqs: list[str]) -> list[str]:
    """Return the subset of requirement strings whose dist is absent/wrong."""
    missing: list[str] = []
    for req in reqs:
        name, pinned = _dist_name_and_pinned_version(req)
        if not name:
            continue
        try:
            installed = importlib_metadata.version(name)
        except importlib_metadata.PackageNotFoundError:
            missing.append(req)
            continue
        except Exception:
            # If metadata lookup itself breaks, assume it needs installing.
            missing.append(req)
            continue
        if pinned and installed.strip() != pinned:
            missing.append(req)
    return missing


def ensure_requirements(auto_install: bool = True) -> bool:
    """Check requirements.txt; pip-install anything missing. Returns True if OK."""
    reqs = _parse_requirement_lines(REQUIREMENTS_FILE)
    missing = _find_missing_requirements(reqs)
    if not missing:
        return True

    print(f"[MTT] Missing {len(missing)} requirement(s):")
    for req in missing:
        print(f"[MTT]   - {req}")

    if not auto_install:
        print("[MTT] Auto-install disabled. Run:")
        print(f"[MTT]   {sys.executable} -m pip install -r {REQUIREMENTS_FILE}")
        return False

    if REQUIREMENTS_FILE.exists():
        cmd = [sys.executable, "-m", "pip", "install", "-r", str(REQUIREMENTS_FILE)]
    else:
        print(f"[MTT] WARNING: {REQUIREMENTS_FILE} not found, installing fallback list.")
        cmd = [sys.executable, "-m", "pip", "install", *missing]

    print("[MTT] Installing missing requirements (this may take a few minutes)...")
    print(f"[MTT] Running: {' '.join(cmd)}")
    try:
        subprocess.check_call(cmd)
    except subprocess.CalledProcessError as exc:
        print(f"[MTT] ERROR: pip install failed with exit code {exc.returncode}.")
        print("[MTT] Try running manually:")
        print(f"[MTT]   {sys.executable} -m pip install -r {REQUIREMENTS_FILE}")
        return False
    except FileNotFoundError as exc:
        print(f"[MTT] ERROR: could not launch pip: {exc}")
        return False

    # Verify the install actually fixed everything.
    still_missing = _find_missing_requirements(reqs)
    if still_missing:
        print("[MTT] ERROR: still missing after install:")
        for req in still_missing:
            print(f"[MTT]   - {req}")
        return False
    print("[MTT] All requirements installed. Launching...")
    return True


def _auto_install_allowed() -> bool:
    """True when pip installs may run without asking (CI / explicit opt-in)."""
    if os.environ.get("MTT_AUTO_INSTALL") == "1":
        return True
    return "--yes" in sys.argv or "-y" in sys.argv


def _ask_install_permission(missing: list[str]) -> bool:
    """Ask the user (plain stdin, no third-party deps) before pip-installing.

    Returns True if installation may proceed. Never raises: a closed/EOF
    stdin or non-tty session means No.
    """
    # Non-interactive sessions must never hang on input() — refuse instead.
    try:
        if not sys.stdin.isatty():
            print("[MTT] Non-interactive session: refusing auto-install.")
            return False
    except Exception:
        return False
    print(f"[MTT] {len(missing)} requirement(s) missing. Install them now? [Y/n]")
    try:
        answer = input("> ").strip().lower()
    except (EOFError, KeyboardInterrupt):
        print("[MTT] Install declined.")
        return False
    return answer in ("", "y", "yes")


def _deps_bootstrap() -> None:
    """Check third-party deps before launch. Never pip-installs unprompted.

    Honors MTT_SKIP_DEPS / --skip-deps (skip the check), --check-deps
    (report-only), and MTT_AUTO_INSTALL=1 / --yes / -y (install without
    asking, for CI / fresh-checkout one-liners). Otherwise the user is
    asked on plain stdin before anything is installed.
    """
    if os.environ.get("MTT_SKIP_DEPS") == "1" or "--skip-deps" in sys.argv:
        return
    reqs = _parse_requirement_lines(REQUIREMENTS_FILE)
    missing = _find_missing_requirements(reqs)
    if "--check-deps" in sys.argv:
        if missing:
            print("[MTT] Missing requirements:")
            for req in missing:
                print(f"[MTT]   - {req}")
            sys.exit(1)
        print("[MTT] All requirements satisfied.")
        sys.exit(0)
    if not missing:
        return
    print(f"[MTT] Missing {len(missing)} requirement(s):")
    for req in missing:
        print(f"[MTT]   - {req}")
    if _auto_install_allowed() or _ask_install_permission(missing):
        ok = ensure_requirements(auto_install=True)
    else:
        print("[MTT] Install declined. Run manually:")
        print(f"[MTT]   {sys.executable} -m pip install -r {REQUIREMENTS_FILE}")
        print("[MTT] Or re-run with --yes to install without asking.")
        ok = False
    if not ok:
        sys.exit(1)


# NOTE: No bootstrap or pip install runs on import — library imports must
# never exit the interpreter. `main()`/`run()` call `_ensure_launcher_deps()`.
_LAUNCHER_IMPORT_ERROR: Exception | None = None

try:
    import questionary
    from questionary import Choice
    from rich.align import Align
    from rich.console import Console
    from rich.markdown import Markdown
    from rich.panel import Panel
    from rich.prompt import Prompt
    from rich.text import Text
except ImportError as _exc:
    # Defer handling to main(): importing `main` must never sys.exit().
    _LAUNCHER_IMPORT_ERROR = _exc
    questionary = None  # type: ignore
    Choice = None  # type: ignore
    Align = None  # type: ignore
    Console = None  # type: ignore
    Markdown = None  # type: ignore
    Panel = None  # type: ignore
    Prompt = None  # type: ignore
    Text = None  # type: ignore


def _ensure_launcher_deps() -> "Console":
    """Bootstrap deps + re-import launcher UI libs. Only called from main().

    Returns a rich Console. Exits (SystemExit) only when actually launching,
    never on `import main`.
    """
    global questionary, Choice, Align, Console, Markdown, Panel, Prompt, Text
    global _LAUNCHER_IMPORT_ERROR, console
    _deps_bootstrap()
    if _LAUNCHER_IMPORT_ERROR is not None or questionary is None or Console is None:
        print("[MTT] Launcher dependencies not importable.")
        reqs = _parse_requirement_lines(REQUIREMENTS_FILE)
        missing = _find_missing_requirements(reqs)
        if _auto_install_allowed() or _ask_install_permission(missing):
            if not ensure_requirements(auto_install=True):
                sys.exit(1)
        else:
            print("[MTT] Cannot show the launcher menu without questionary/rich. Run:")
            print(f"[MTT]   {sys.executable} -m pip install -r {REQUIREMENTS_FILE}")
            sys.exit(1)
        import questionary as _q
        from questionary import Choice as _Choice
        from rich.align import Align as _Align
        from rich.console import Console as _Console
        from rich.markdown import Markdown as _Markdown
        from rich.panel import Panel as _Panel
        from rich.prompt import Prompt as _Prompt
        from rich.text import Text as _Text
        questionary = _q
        Choice = _Choice
        Align = _Align
        Console = _Console
        Markdown = _Markdown
        Panel = _Panel
        Prompt = _Prompt
        Text = _Text
        _LAUNCHER_IMPORT_ERROR = None
    console = Console()
    return console


try:
    console = Console() if Console is not None else None  # type: ignore
except Exception:
    console = None  # type: ignore

RELEASE_NOTES_DIR = BASE_DIR / "docs" / "release_notes"

# ---------------------------------------------------------------------------
# Main launcher config + first-run onboarding.
#
# `main_config.xml` lives next to main.py and is created automatically with
# sane defaults. The `onboarding_run` flag tracks whether the guided setup
# has completed so we only prompt once (re-runnable from the main menu).
# ---------------------------------------------------------------------------

MAIN_CONFIG_PATH = BASE_DIR / "main_config.xml"

# All values are stored as strings in XML; booleans use "true"/"false".
# "unknown" means the user chose Skip for that question.
DEFAULT_MAIN_CONFIG: dict[str, str] = {
    "onboarding_run": "false",
    "has_numpad": "unknown",
    "mod_support_enabled": "false",
    "multiplayer_enabled": "false",
    "main_profile_username": "",
    "controller_support": "unknown",
    "send_crash_reports": "false",
}

# Main profile usernames: letters/numbers only, 1-30 chars, no special chars.
USERNAME_RE = re.compile(r"^[A-Za-z0-9]{1,30}$")


def get_main_config_path(path: str | Path | None = None) -> Path:
    """Resolve which main_config.xml path to use (override for tests)."""
    return Path(path) if path is not None else MAIN_CONFIG_PATH


def is_valid_profile_username(name: str | None) -> bool:
    """Check multiplayer profile name rules: alphanumeric, 1-30 chars."""
    if not isinstance(name, str):
        return False
    return USERNAME_RE.match(name) is not None


def load_main_config(path: str | Path | None = None) -> dict[str, str]:
    """Read main_config.xml, merging over defaults. Never raises.

    Missing file / corrupt XML / missing keys all fall back to defaults
    so the launcher always has a usable config dict.
    """
    config_path = get_main_config_path(path)
    config = dict(DEFAULT_MAIN_CONFIG)
    try:
        import xml.etree.ElementTree as ET

        tree = ET.parse(str(config_path))
        root = tree.getroot()
        for key in DEFAULT_MAIN_CONFIG:
            node = root.find(key)
            if node is not None and node.text is not None:
                text = node.text.strip()
                # Empty username tag means "null"/unset — keep as "".
                if text or key == "main_profile_username":
                    config[key] = text
    except FileNotFoundError:
        pass
    except Exception as exc:
        console.print(
            f"[yellow]Warning: could not parse {config_path.name} ({exc}); using defaults.[/yellow]"
        )
    # Normalise boolean-ish fields to canonical lowercase values.
    for key in (
        "onboarding_run",
        "mod_support_enabled",
        "multiplayer_enabled",
        "send_crash_reports",
    ):
        config[key] = config[key].strip().lower()
        if config[key] not in ("true", "false"):
            config[key] = DEFAULT_MAIN_CONFIG[key]
    for key in ("has_numpad", "controller_support"):
        config[key] = config[key].strip().lower()
        if config[key] not in ("true", "false", "unknown"):
            config[key] = DEFAULT_MAIN_CONFIG[key]
    config["main_profile_username"] = config["main_profile_username"].strip()
    if config["main_profile_username"] and not is_valid_profile_username(
        config["main_profile_username"]
    ):
        # Don't carry forward a username that breaks current rules.
        config["main_profile_username"] = ""
    return config


def save_main_config(
    config: dict[str, str], path: str | Path | None = None
) -> Path:
    """Write the config dict to main_config.xml. Returns the path written."""
    import xml.etree.ElementTree as ET
    from xml.dom import minidom

    config_path = get_main_config_path(path)
    root = ET.Element("main_config")
    for key in DEFAULT_MAIN_CONFIG:
        child = ET.SubElement(root, key)
        child.text = str(config.get(key, DEFAULT_MAIN_CONFIG[key]))
    # Pretty-print with a header comment so the file is human-editable.
    rough = ET.tostring(root, encoding="utf-8")
    pretty = minidom.parseString(rough).toprettyxml(indent="    ", encoding="UTF-8")
    assert isinstance(pretty, bytes)
    text = pretty.decode("utf-8")
    lines = text.splitlines(keepends=True)
    # Insert explanatory comment after the XML declaration line.
    if lines and lines[0].startswith("<?xml"):
        lines.insert(
            1, "<!-- Milk Toast Taco launcher config. Edit by hand or re-run onboarding. -->\n"
        )
        text = "".join(lines)
    config_path.write_text(text, encoding="utf-8")
    return config_path


def ensure_main_config(path: str | Path | None = None) -> dict[str, str]:
    """Load main_config.xml, creating it with defaults if it doesn't exist."""
    config_path = get_main_config_path(path)
    if not config_path.exists():
        config = dict(DEFAULT_MAIN_CONFIG)
        try:
            save_main_config(config, config_path)
        except OSError as exc:
            console.print(
                f"[yellow]Warning: could not create {config_path.name}: {exc}[/yellow]"
            )
        return config
    return load_main_config(config_path)


def _onboarding_style() -> "questionary.Style":
    """Shared questionary style matching the rest of the launcher."""
    return questionary.Style(
        [
            ("qmark", "fg:cyan bold"),
            ("question", "bold white"),
            ("answer", "fg:green bold"),
            ("pointer", "fg:magenta bold"),
            ("highlighted", "fg:cyan bold"),
            ("selected", "fg:green bold"),
        ]
    )


def run_onboarding(
    config: dict[str, str] | None = None,
    path: str | Path | None = None,
    force: bool = False,
) -> dict[str, str]:
    """Run the guided first-time setup, save to main_config.xml, return config.

    Args:
        config: starting config (defaults to whatever is on disk).
        path: override config file location (used by tests).
        force: if True, jump straight into the questions (used by the
            "Re-run onboarding" menu entry); otherwise ask the
            Welcome Yes/Skip prompt first.
    """
    config_path = get_main_config_path(path)
    if config is None:
        config = ensure_main_config(config_path)
    else:
        config = {**DEFAULT_MAIN_CONFIG, **config}
    style = _onboarding_style()

    show_header(compact=True)
    console.print(
        Panel(
            "[bold cyan]Welcome to Milk Toast Taco![/bold cyan]\n"
            "[dim]Let's get you set up. This only takes a minute.[/dim]",
            title="[bold white]Onboarding[/bold white]",
            border_style="cyan",
        )
    )

    # Step 0: opt in (skipped on forced re-runs from the main menu).
    if not force:
        welcome = questionary.select(
            "Welcome to Milk Toast Taco! Would you like to complete onboarding?",
            choices=[
                Choice("Yes, set things up", value="yes"),
                Choice("Skip for now", value="skip"),
            ],
            style=style,
        ).ask()
        if welcome != "yes":
            # Mark as run so we don't nag on every launch; the user can
            # re-run anytime from the main menu to answer for real.
            config["onboarding_run"] = "true"
            try:
                save_main_config(config, config_path)
            except OSError as exc:
                console.print(f"[red]Could not save {config_path.name}: {exc}[/red]")
            console.print(
                "\n[yellow]Onboarding skipped. Defaults saved — "
                "pick 'Re-run onboarding' from the main menu anytime.[/yellow]"
            )
            console.print()
            Prompt.ask("[dim]Press Enter to continue to the main menu[/dim]", default="")
            return config

    # Q1: numpad (Yes / No / Skip -> "unknown").
    numpad = questionary.select(
        "Does your keyboard have a numpad?",
        choices=[
            Choice("Yes", value="true"),
            Choice("No", value="false"),
            Choice("Skip", value="unknown"),
        ],
        style=style,
    ).ask()
    config["has_numpad"] = (
        numpad if numpad in ("true", "false", "unknown") else "unknown"
    )

    yes_choice = Choice("Yes", value="true")
    no_choice = Choice("No", value="false")

    # Q2: mod support (Yes / No).
    mods = questionary.select(
        "Would you like to enable mod support for Milk Toast Taco?",
        choices=[yes_choice, no_choice],
        default=no_choice,
        style=style,
    ).ask()
    config["mod_support_enabled"] = "true" if mods == "true" else "false"

    # Q3: multiplayer (Yes / No). Yes -> pick a profile username.
    multiplayer = questionary.select(
        "Would you like to enable multiplayer support for Milk Toast Taco?",
        choices=[yes_choice, no_choice],
        default=no_choice,
        style=style,
    ).ask()
    if multiplayer == "true":
        config["multiplayer_enabled"] = "true"
        username: str | None = None
        while True:
            username = questionary.text(
                "Pick your main profile username (letters/numbers only, max 30 characters):",
                style=style,
            ).ask()
            if username is None:
                # Aborted (Ctrl+C): fall back to multiplayer off.
                config["multiplayer_enabled"] = "false"
                config["main_profile_username"] = ""
                break
            username = username.strip()
            if is_valid_profile_username(username):
                config["main_profile_username"] = username
                break
            console.print(
                "[red]Invalid username. Use letters and numbers only, "
                "1-30 characters, no special characters.[/red]"
            )
    else:
        # Declined (or aborted prompt): multiplayer off, no profile.
        config["multiplayer_enabled"] = "false"
        config["main_profile_username"] = ""

    # Q4: controller support (Yes / No / Skip -> "unknown").
    controller = questionary.select(
        "Would you like to enable controller support for Milk Toast Taco?",
        choices=[
            Choice("Yes", value="true"),
            Choice("No", value="false"),
            Choice("Skip", value="unknown"),
        ],
        style=style,
    ).ask()
    config["controller_support"] = (
        controller if controller in ("true", "false", "unknown") else "unknown"
    )

    # Q5: anonymous crash reports (Yes / No, default No).
    crash = questionary.select(
        "Would you like to allow sending of anonymous game crash "
        "information to WoofWorks Studios?",
        choices=[yes_choice, no_choice],
        default=no_choice,
        style=style,
    ).ask()
    config["send_crash_reports"] = "true" if crash == "true" else "false"

    # Done: flag completion and persist.
    config["onboarding_run"] = "true"
    try:
        save_main_config(config, config_path)
    except OSError as exc:
        console.print(f"[red]Could not save {config_path.name}: {exc}[/red]")
        console.print()
        Prompt.ask("[dim]Press Enter to continue[/dim]", default="")
        return config

    console.print()
    console.print(
        Panel(
            "[bold green]You have completed onboarding![/bold green]\n"
            f"[dim]Settings saved to `{config_path.name}`[/dim]",
            title="[bold white]All done[/bold white]",
            border_style="green",
        )
    )
    console.print()
    Prompt.ask("[dim]Press Enter to continue to the main menu[/dim]", default="")
    return config


def maybe_run_startup_onboarding(path: str | Path | None = None) -> dict[str, str]:
    """Ensure the config exists; run onboarding first if never completed."""
    config = ensure_main_config(path)
    if config.get("onboarding_run", "false") != "true":
        config = run_onboarding(config=config, path=path, force=False)
    return config

BANNER = r"""
░▒█▀▄▀█░░▀░░█░░█░▄░░░▀▀█▀▀░▄▀▀▄░█▀▀▄░█▀▀░▀█▀░░░▀▀█▀▀░█▀▀▄░█▀▄░▄▀▀▄░░
░▒█▒█▒█░░█▀░█░░█▀▄░░░░▒█░░░█░░█░█▄▄█░▀▀▄░░█░░░░░▒█░░░█▄▄█░█░░░█░░█░░
░▒█░░▒█░▀▀▀░▀▀░▀░▀░░░░▒█░░░░▀▀░░▀░░▀░▀▀▀░░▀░░░░░▒█░░░▀░░▀░▀▀▀░░▀▀░░░
"""


def _clear_screen():
    """Best-effort clear: rich clear + native cls/clear.

    `console.clear()` alone leaves old banners in scrollback / some
    Windows terminals, which stacked the big logo 3x when drilling
    Main -> Release Notes -> Note detail.
    """
    try:
        console.clear()
    except Exception:
        pass
    try:
        os.system("cls" if os.name == "nt" else "clear")
    except Exception:
        pass


def show_header(compact: bool = False):
    """Print the launcher header. Compact = small bar for sub-menus (no big logo)."""
    _clear_screen()
    if compact:
        console.print(
            Panel.fit(
                "[bold cyan]Milk Toast Taco[/bold cyan] [dim]| Simulation Engine Control Panel v2.4.0[/dim]",
                border_style="magenta",
            )
        )
        console.print()
        return
    console.print(Align.center(Text(BANNER, style="bold cyan")))
    console.print(
        Align.center(
            Panel.fit(
                "[bold yellow]Simulation Engine Control Panel[/bold yellow] [dim]| v2.4.0[/dim]",
                border_style="magenta",
            )
        )
    )
    console.print()


def _launch_module(label: str, module: str, run_attr: str, booting: str,
                   loading: str, launching: str, hint: str, tip: str) -> None:
    """Launch a renderer/dashboard in a subprocess, failing gracefully.

    The child runs in a subprocess so its event loop / sys.exit() can never
    kill the launcher TUI: non-zero exits and signals become a one-line
    warning, and only an OSError/FileNotFoundError starting the subprocess
    itself falls back to a direct import (which swallows SystemExit).
    """
    show_header(compact=True)
    console.print(Panel(f"[bold green]{booting}[/bold green]", border_style="green"))

    with console.status(f"[bold green]{loading}[/bold green]", spinner="dots"):
        time.sleep(0.6)

    console.print(f"[bold cyan]{launching}[/bold cyan]")
    console.print(f"[dim]{hint}[/dim]\n")

    # Prefer subprocess so the child main loop + sys.exit() doesn't kill the launcher.
    # Falls back to direct import if the subprocess can't start (e.g. embedded test harness).
    try:
        result = subprocess.run([sys.executable, "-m", module])
    except KeyboardInterrupt:
        console.print(f"\n[yellow]{label} interrupted by user.[/yellow]")
    except OSError as exc:
        # Subprocess itself failed to start — try direct import before giving up.
        console.print(f"[red]Subprocess launch failed ({exc}), trying direct import...[/red]")
        _run_direct(label, module, run_attr, tip)
    except Exception as exc:
        console.print(f"[red]Subprocess launch failed ({exc}), trying direct import...[/red]")
        _run_direct(label, module, run_attr, tip)
    else:
        if result.returncode == 0:
            console.print(f"[green]{label} closed cleanly.[/green]")
        else:
            console.print(f"[yellow]{label} exited with code {result.returncode}.[/yellow]")

    console.print()
    Prompt.ask("[dim]Press Enter to return to main menu[/dim]", default="")


def _run_direct(label: str, module: str, run_attr: str, tip: str) -> None:
    """Direct-import fallback when the subprocess can't start. Never raises."""
    try:
        mod = __import__(module, fromlist=[run_attr])
        entry = getattr(mod, run_attr)
    except Exception as exc:
        console.print(f"[red]Failed to launch {label}: {exc}[/red]")
        console.print(f"[dim]Tip: run manually with: python -m {module}[/dim]")
        return
    try:
        entry()
    except SystemExit as se:
        # Child modules call sys.exit() on quit/error — 0/None means success.
        code = se.code if se.code is not None else 0
        if code == 0:
            console.print(f"[green]{label} closed cleanly.[/green]")
        else:
            console.print(f"[yellow]{label} exited with code {code}.[/yellow]")
    except Exception as exc:
        console.print(f"[red]Failed to launch {label}: {exc}[/red]")
        console.print(f"[dim]{tip}[/dim]")


def launch_ascii_renderer():
    _launch_module(
        label="Renderer",
        module="game.core.renderer.Ascii1.ascii",
        run_attr="main",
        booting="Booting ASCII Renderer Engine...",
        loading="Loading environment maps and shader buffers...",
        launching=">>> Launching ASCII Renderer...",
        hint="Close the pygame window or press Esc to return to the launcher.",
        tip="Tip: run manually with: python -m game.core.renderer.Ascii1.ascii",
    )


def launch_dashboard_v2():
    _launch_module(
        label="Dashboard V2",
        module="game.core.renderer.dashboard_v2.dashboard_v2",
        run_attr="run",
        booting="Booting Dashboard V2...",
        loading="Loading XMB themes and system debugger...",
        launching=">>> Launching Dashboard V2...",
        hint="Close the Dashboard V2 window or press Esc to return to the launcher.",
        tip="Tip: run manually with: python -m game.core.renderer.dashboard_v2.dashboard_v2",
    )


def launch_dashboard_v5():
    _launch_module(
        label="Dashboard V5",
        module="game.core.renderer.dashboard_v5.dashboardv5",
        run_attr="run",
        booting="Booting Dashboard V5...",
        loading="Loading command registry and prompt...",
        launching=">>> Launching Dashboard V5...",
        hint="Type 'exit' or 'launcher' (or Ctrl+C twice) to return to the launcher.",
        tip="Tip: run manually with: python -m game.core.renderer.dashboard_v5.dashboardv5",
    )


# Sample scene so the 3D scene view never opens empty on first run. Only
# written when no scene file exists yet — never overwrites live sim data.
_SAMPLE_SCENE = {
    "entities": [
        {"id": 1, "pos": [0, 0, 0], "label": "origin"},
        {"id": 2, "pos": [6, 0, 2], "label": "sample"},
        {"id": 3, "pos": [-5, 2, 4], "label": "sample"},
        {"id": 4, "pos": [2, -4, 8], "label": "sample"},
        {"id": 5, "pos": [-7, -3, 1], "label": "sample"},
        {"id": 6, "pos": [10, 4, 5], "label": "sample"},
    ]
}


def launch_engine_3d():
    """Launch the Rust 3D engine example (mtt_cube): demo cube or scene view.

    Prefers the prebuilt binary (non-blocking spawn, menu stays usable).
    Falls back to `cargo run` (builds on first run — slow) or a clear error
    when neither exists. Opening the window never kills the launcher. Never
    raises.
    """
    import json as _json
    import shutil as _shutil
    from pathlib import Path as _Path

    show_header(compact=True)
    try:
        from engine.mtt_engine import render_wgpu as _rw
    except Exception as exc:
        console.print(f"[red]Could not load 3D engine helpers: {exc}[/red]")
        console.print()
        Prompt.ask("[dim]Press Enter to return to main menu[/dim]", default="")
        return

    style = questionary.Style(
        [
            ("qmark", "fg:cyan bold"),
            ("question", "bold white"),
            ("answer", "fg:green bold"),
            ("pointer", "fg:magenta bold"),
            ("highlighted", "fg:cyan bold"),
            ("selected", "fg:green bold"),
        ]
    )
    demo_label = "Demo cube (spinning cube)"
    scene_label = "Scene view (ECS entities from scene file)"
    back_label = "Back to main menu"
    pick = questionary.select(
        "3D engine (Rust) — what would you like to open?",
        choices=[
            Choice(demo_label, value="demo"),
            Choice(scene_label, value="scene"),
            Choice(back_label, value="__back__"),
        ],
        style=style,
    ).ask()
    # Some questionary versions hand back the display label, not the value.
    if pick is None or pick == "__back__" or pick == back_label:
        return
    want_scene = pick == "scene" or pick == scene_label

    scene_path = None
    if want_scene:
        scene_path = _rw.default_scene_path()
        try:
            if not _Path(scene_path).is_file():
                _Path(scene_path).write_text(_json.dumps(_SAMPLE_SCENE), encoding="utf-8")
        except Exception as exc:
            console.print(f"[yellow]Could not prepare scene file: {exc}[/yellow]")

    info = _rw.how_to_run()
    if info.get("built"):
        if want_scene:
            result = _rw.launch_scene_file(scene_path)
        else:
            result = _rw.launch_cube()
        if result.get("status") == "success":
            console.print(
                Panel(
                    f"[bold green]3D engine launched (pid {result.get('pid')}).[/bold green]\n"
                    "[dim]Drag to orbit, wheel to zoom, WASD to pan, Space for auto-rotate, Esc to quit.[/dim]",
                    title="[bold white]MTT 3D engine[/bold white]",
                    border_style="green",
                )
            )
        else:
            console.print(
                Panel(
                    f"[red]Launch failed: {result.get('message')}[/red]",
                    title="[bold white]MTT 3D engine[/bold white]",
                    border_style="red",
                )
            )
        console.print()
        Prompt.ask("[dim]Press Enter to return to main menu[/dim]", default="")
        return

    # No binary: offer a cargo build+run, or a clear pointer to Rust setup.
    if _shutil.which("cargo") is None:
        console.print(
            Panel(
                "[red]No built mtt_cube and no cargo found.[/red]\n"
                "[dim]Install Rust from https://rustup.rs, then re-run this entry\n"
                "(it will build the engine automatically on first launch).[/dim]",
                title="[bold white]MTT 3D engine[/bold white]",
                border_style="red",
            )
        )
        console.print()
        Prompt.ask("[dim]Press Enter to return to main menu[/dim]", default="")
        return

    build = questionary.select(
        "Binary not built yet — build and launch with cargo? (first build takes a few minutes)",
        choices=[
            Choice("Yes, build and launch", value="yes"),
            Choice("No, back to main menu", value="no"),
        ],
        style=style,
    ).ask()
    if build != "yes" and build != "Yes, build and launch":
        return
    console.print(
        Panel(
            "[bold green]Building and launching (first build downloads crates, grab a drink)...[/bold green]",
            border_style="green",
        )
    )
    try:
        cmd = ["cargo", "run", "--manifest-path", str(info.get("manifest", "engine/native/Cargo.toml")),
               "--bin", "mtt_cube"]
        if want_scene and scene_path:
            cmd += ["--scene", scene_path]
        finished = subprocess.run(cmd)
        if finished.returncode == 0:
            console.print("[green]3D engine closed cleanly.[/green]")
        else:
            console.print(f"[yellow]3D engine exited with code {finished.returncode}.[/yellow]")
    except KeyboardInterrupt:
        console.print("\n[yellow]Build/launch interrupted by user.[/yellow]")
    except Exception as exc:
        console.print(f"[red]Build/launch failed: {exc}[/red]")
    console.print()
    Prompt.ask("[dim]Press Enter to return to main menu[/dim]", default="")


def show_tips():
    show_header(compact=True)

    tips = [
        "[bold cyan]Tip 1:[/bold cyan] Milk Toast Taco is currently ... not very playable... im working on it!",
        "[bold cyan]Tip 2:[/bold cyan] This should be a very helpful tip, but... its not. So just use your imagination.",
        "[bold cyan]Tip 3:[/bold cyan] Despite the name, neither dairy, bread, nor Mexican cuisine affects system performance.",
    ]

    for tip in tips:
        console.print(
            Panel(tip, border_style="blue", title="[bold white]Pro Tip[/bold white]")
        )
        time.sleep(0.3)

    console.print()
    Prompt.ask("[dim]Press Enter to return to main menu[/dim]", default="")


RELEASE_NOTE_DATE_RE = re.compile(r"(?P<day>\d{2})-(?P<month>\d{2})-(?P<year>\d{4})")


def _is_hidden_release_note(path: Path) -> bool:
    """Guide/readme/helper files live in the folder but never list."""
    name = path.name.lower()
    return (
        name.startswith("_")
        or name.startswith(".")
        or name == "readme.md"
        or "guide" in name
    )


def parse_release_note_date(path: Path):
    """Parse DD-MM-YYYY from a release-note filename. Returns date or None."""
    from datetime import date as _date

    match = RELEASE_NOTE_DATE_RE.search(path.stem)
    if not match:
        return None
    try:
        return _date(
            int(match.group("year")),
            int(match.group("month")),
            int(match.group("day")),
        )
    except ValueError:
        return None


def format_release_note_date(path: Path) -> str:
    """Display DD-MM-YYYY.md as DD/MM/YYYY (slashes are illegal in filenames)."""
    parsed = parse_release_note_date(path)
    if parsed is not None:
        return parsed.strftime("%d/%m/%Y")
    return path.stem.replace("-", "/")


def list_release_notes(notes_dir: Path | None = None) -> list[Path]:
    """Return date-named release notes (DD-MM-YYYY.md), newest first.

    Skips helper files (guide/readme/_*). Files without a valid date
    sort after dated ones, then by name/mtime.
    """
    from datetime import date as _date

    directory = notes_dir or RELEASE_NOTES_DIR
    try:
        files = [
            p
            for p in directory.iterdir()
            if p.is_file() and p.suffix.lower() == ".md" and not _is_hidden_release_note(p)
        ]
    except OSError:
        return []

    def _sort_key(p: Path):
        parsed = parse_release_note_date(p)
        try:
            mtime = p.stat().st_mtime if p.exists() else 0
        except OSError:
            mtime = 0
        # Dated notes first (newest first via reverse=True); undated sink.
        return (parsed is not None, parsed or _date.min, mtime, p.name)

    files.sort(key=_sort_key, reverse=True)
    return files


def get_release_note_title(path: Path) -> str:
    """Pretty title for a release note: first '# ...' line, else DD/MM/YYYY."""
    try:
        with path.open(encoding="utf-8") as handle:
            for raw_line in handle:
                line = raw_line.strip()
                if line.startswith("#"):
                    return line.lstrip("#").strip()
    except OSError:
        pass
    return format_release_note_date(path)


def show_release_note(path: str | Path):
    """Render a single release note nicely with rich Markdown."""
    show_header(compact=True)
    # Accept str (filename or path) or Path — questionary may hand back strs.
    if isinstance(path, Path):
        note_path = path
    else:
        candidate = Path(str(path))
        note_path = candidate if candidate.is_absolute() else RELEASE_NOTES_DIR / candidate
        if not note_path.exists():
            # Fall back to matching by filename against known notes.
            for known in list_release_notes():
                if known.name == candidate.name or str(known) == str(path):
                    note_path = known
                    break
    path = note_path
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as exc:
        console.print(f"[red]Could not read {path.name}: {exc}[/red]")
        console.print()
        Prompt.ask("[dim]Press Enter to go back[/dim]", default="")
        return
    title = get_release_note_title(path)
    try:
        console.print(
            Panel(
                Markdown(text),
                title=f"[bold white]{title}[/bold white]",
                subtitle=f"[dim]{path.name}[/dim]",
                border_style="green",
            )
        )
    except UnicodeEncodeError:
        # Windows legacy console (cp1252) can't render some unicode
        # (e.g. arrows). Fall back to plain text with replacements.
        safe_text = text.encode(
            getattr(console.file, "encoding", None) or "cp1252", errors="replace"
        ).decode(
            getattr(console.file, "encoding", None) or "cp1252", errors="replace"
        )
        safe_title = title.encode("ascii", errors="replace").decode("ascii")
        console.print(
            Panel(
                safe_text,
                title=f"[bold white]{safe_title}[/bold white]",
                subtitle=f"[dim]{path.name}[/dim]",
                border_style="green",
            )
        )
    console.print()
    Prompt.ask("[dim]Press Enter to go back to release notes[/dim]", default="")


def show_release_notes():
    """Browse docs/release_notes/: list, read, and go back to the menu."""
    while True:
        show_header(compact=True)
        notes = list_release_notes()
        if not notes:
            console.print(
                Panel(
                    "[yellow]No release notes found.[/yellow]\n"
                    f"[dim]Looked in: {RELEASE_NOTES_DIR}[/dim]",
                    title="[bold white]Release Notes[/bold white]",
                    border_style="yellow",
                )
            )
            console.print()
            Prompt.ask("[dim]Press Enter to return to main menu[/dim]", default="")
            return

        # NOTE: values are plain filename strings (not Path objects) because
        # some questionary versions hand back the display label instead of
        # the value object, which previously crashed "Back" with
        # AttributeError: 'str' object has no attribute 'read_text'.
        choices = [
            Choice(
                f"{format_release_note_date(p)} — {get_release_note_title(p)}",
                value=p.name,
            )
            for p in notes
        ]
        choices.append(Choice("Back to main menu", value="__back__"))

        selected = questionary.select(
            "Release Notes — pick one to read:",
            choices=choices,
            style=questionary.Style(
                [
                    ("qmark", "fg:cyan bold"),
                    ("question", "bold white"),
                    ("answer", "fg:green bold"),
                    ("pointer", "fg:magenta bold"),
                    ("highlighted", "fg:cyan bold"),
                    ("selected", "fg:green bold"),
                ]
            ),
        ).ask()

        if selected is None or selected == "__back__" or selected == "Back to main menu":
            return
        # If questionary returns the display label instead of the value,
        # resolve it back to the note (label format: "DATE — title").
        note_path: Path | None = None
        for note in notes:
            label = f"{format_release_note_date(note)} — {get_release_note_title(note)}"
            if selected == note.name or selected == label or selected == str(note):
                note_path = note
                break
        if note_path is None:
            # Last resort: treat selection as a filename under the notes dir.
            candidate = RELEASE_NOTES_DIR / str(selected)
            note_path = candidate if candidate.exists() else None
        if note_path is None:
            console.print(f"[red]Could not find release note: {selected}[/red]")
            console.print()
            Prompt.ask("[dim]Press Enter to continue[/dim]", default="")
            continue
        show_release_note(note_path)


def main():
    # Ensure third-party launcher deps (bootstrap + imports). This is the
    # only place that may sys.exit() — `import main` never does.
    _ensure_launcher_deps()
    # First-run guided setup (creates main_config.xml if needed). After this
    # returns we always have a config and the user is at the normal menu.
    maybe_run_startup_onboarding()

    while True:
        show_header()

        choice = questionary.select(
            "What would you like to do?",
            choices=[
                Choice("Launch ASCII renderer", value="ascii"),
                Choice("Launch 3D engine (Rust)", value="engine3d"),
                Choice("Launch Dashboard V2 (Soft Deprecated)", value="dashboard_v2"),
                Choice("Launch Dashboard V5 (Command Prompt)", value="dashboard_v5"),
                Choice("Release Notes", value="release_notes"),
                Choice("Tips", value="tips"),
                Choice("Re-run onboarding", value="onboarding"),
                Choice("Quit", value="quit"),
            ],
            style=questionary.Style(
                [
                    ("qmark", "fg:cyan bold"),
                    ("question", "bold white"),
                    ("answer", "fg:green bold"),
                    ("pointer", "fg:magenta bold"),
                    ("highlighted", "fg:cyan bold"),
                    ("selected", "fg:green bold"),  # <-- Changed 'active' to 'bold'
                ]
            ),
        ).ask()

        if choice == "ascii":
            launch_ascii_renderer()
        elif choice == "engine3d":
            launch_engine_3d()
        elif choice == "dashboard_v2":
            launch_dashboard_v2()
        elif choice == "dashboard_v5":
            launch_dashboard_v5()
        elif choice == "release_notes":
            show_release_notes()
        elif choice == "tips":
            show_tips()
        elif choice == "onboarding":
            run_onboarding(force=True)
        elif choice == "quit" or choice is None:
            _clear_screen()
            console.print(
                "[bold magenta]Shutting down Milk Toast Taco launcher. Goodbye![/bold magenta]"
            )
            sys.exit()


# Backwards-compat alias: pyproject previously pointed at `main:run`.
# `run` simply forwards to `main` so old entry points keep working.
def run():
    """Legacy entry-point alias for `main`."""
    return main()


if __name__ == "__main__":
    main()
