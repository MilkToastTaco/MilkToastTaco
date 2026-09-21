import sys
import os
from pathlib import Path

# Add project root to path so we can import game.core
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import shlex
import ast
import traceback
from textual.app import App, ComposeResult
from textual.widgets import Header, Footer, Input, RichLog
from textual.containers import Horizontal, Vertical
from textual.binding import Binding
from textual.suggester import Suggester
from rich.text import Text
from rich.panel import Panel

from game.core.command_registry import execute, list_commands, autodiscover, get_command, get_commands_dict
from game.core.bus import subscribe, Event, list_subscriptions, list_event_topics

class MTTSuggester(Suggester):
    def __init__(self):
        super().__init__(case_sensitive=False)
        
    async def get_suggestion(self, value: str) -> str | None:
        if not value:
            return None
            
        cmds = get_commands_dict()
        
        # If no space, suggest command names
        if " " not in value:
            val_lower = value.lower()
            
            # check builtins
            for b in ["help ", "list ", "bus ", "clear "]:
                if b.startswith(val_lower):
                    return value + b[len(val_lower):]
                    
            # check real commands
            for cmd in sorted(cmds.keys()):
                if cmd.startswith(val_lower):
                    return value + cmd[len(val_lower):] + " "
            return None

        # There is a space, suggest arguments
        parts = value.split(maxsplit=1)
        cmd_name = parts[0].lower()
        
        spec = cmds.get(cmd_name)
        if not spec:
            # Builtins
            if cmd_name == "help":
                arg = parts[1] if len(parts) > 1 else ""
                arg_lower = arg.lower()
                for cmd in sorted(cmds.keys()):
                    if cmd.startswith(arg_lower):
                        base = value[:-len(arg)] if arg else value
                        return base + cmd
            return None
            
        # For actual commands, suggest kwargs
        params = [p["name"] for p in spec.params]
        
        if value.endswith(" "):
            last_token = ""
            base_val = value
        else:
            # Need to find the last token
            last_token = value.split()[-1]
            base_val = value[:-len(last_token)]
            
        last_lower = last_token.lower()
        for p in params:
            kw = p + "="
            if kw.startswith(last_lower) and last_lower != kw:
                return base_val + kw
                
        return None

def parse_arguments(arg_string: str):
    try:
        parts = shlex.split(arg_string)
    except Exception as e:
        # Fallback if shlex fails (e.g. unclosed quotes)
        parts = arg_string.split()
    
    args = []
    kwargs = {}
    for part in parts:
        if "=" in part and part.split("=", 1)[0].isidentifier():
            k, v = part.split("=", 1)
            try:
                kwargs[k] = ast.literal_eval(v)
            except (ValueError, SyntaxError):
                kwargs[k] = v
        else:
            try:
                args.append(ast.literal_eval(part))
            except (ValueError, SyntaxError):
                args.append(part)
    return args, kwargs


class MTTTerminal(App):
    """MTT Diagnostics Terminal"""

    CSS = """
    Screen {
        layout: vertical;
    }
    #main-container {
        layout: horizontal;
        height: 1fr;
    }
    #bus-panel {
        width: 1fr;
        height: 1fr;
        border: solid green;
        border-title-color: green;
        border-title-align: center;
    }
    #cmd-panel {
        width: 1fr;
        height: 1fr;
        border: solid blue;
        border-title-color: blue;
        border-title-align: center;
    }
    Input {
        dock: bottom;
        margin: 1 1;
    }
    """

    BINDINGS = [
        Binding("ctrl+c", "quit", "Quit", show=True),
        Binding("ctrl+l", "clear_logs", "Clear Logs", show=True),
    ]

    def __init__(self):
        super().__init__()
        self._bus_unsub = None

    def compose(self) -> ComposeResult:
        yield Header(show_clock=True)
        with Horizontal(id="main-container"):
            self.bus_log = RichLog(id="bus-panel", highlight=True, markup=True)
            self.bus_log.border_title = "Event Bus"
            yield self.bus_log

            self.cmd_log = RichLog(id="cmd-panel", highlight=True, markup=True)
            self.cmd_log.border_title = "Command Output"
            yield self.cmd_log
        yield Input(
            placeholder="Enter command (e.g. 'help', 'list', or 'player.move')...", 
            id="command-input",
            suggester=MTTSuggester()
        )
        yield Footer()

    def on_mount(self) -> None:
        # Force autodiscovery of commands so they are all available
        autodiscover(force=True)
        
        self.cmd_log.write("[bold cyan]MTT Diagnostics Terminal[/bold cyan]")
        self.cmd_log.write("Type [yellow]help[/yellow] or [yellow]list[/yellow] to see available commands.")
        self.cmd_log.write("Type [yellow]bus[/yellow] to see active bus listeners and topics.")
        self.cmd_log.write("=" * 40)

        # Subscribe to all bus events
        self._bus_unsub = subscribe("**", self.on_bus_event)
        
        # Focus input
        self.query_one(Input).focus()

    def on_unmount(self) -> None:
        if self._bus_unsub:
            self._bus_unsub()

    def on_bus_event(self, event: Event) -> None:
        # We need to dispatch to the UI thread to update the RichLog safely
        self.call_from_thread(self._write_bus_event, event)

    def _write_bus_event(self, event: Event) -> None:
        try:
            payload_str = str(event.payload)
            if len(payload_str) > 200:
                payload_str = payload_str[:197] + "..."
            
            topic_color = "magenta" if event.topic.startswith("ecs.") else "green"
            msg = f"[[dim]{event.timestamp[-12:]}[/dim]] [[bold {topic_color}]{event.topic}[/bold {topic_color}]] Src:[yellow]{event.source}[/yellow] Payload:{payload_str}"
            self.bus_log.write(msg)
        except Exception:
            pass

    def action_clear_logs(self) -> None:
        self.bus_log.clear()
        self.cmd_log.clear()
        self.cmd_log.write("[italic]Logs cleared.[/italic]")

    def on_input_submitted(self, message: Input.Submitted) -> None:
        user_input = message.value.strip()
        message.input.value = ""
        
        if not user_input:
            return

        self.cmd_log.write(f"\n[bold white]> {user_input}[/bold white]")
        
        parts = user_input.split(maxsplit=1)
        cmd_name = parts[0].lower()
        arg_string = parts[1] if len(parts) > 1 else ""

        if cmd_name in ["help", "list"]:
            self._handle_help(arg_string)
            return
            
        if cmd_name == "bus":
            self._handle_bus_info()
            return
            
        if cmd_name == "clear":
            self.action_clear_logs()
            return

        # Attempt to run a registered command
        try:
            args, kwargs = parse_arguments(arg_string)
            result = execute(cmd_name, *args, **kwargs)
            
            if result.get("status") == "success":
                self.cmd_log.write(f"[bold green]Success:[/bold green] {result.get('result')}")
            else:
                msg = result.get("message", str(result))
                self.cmd_log.write(f"[bold red]Error:[/bold red] {msg}")
        except Exception as e:
            self.cmd_log.write(f"[bold red]Exception:[/bold red] {traceback.format_exc()}")
            
    def _handle_help(self, arg_string: str) -> None:
        if arg_string:
            spec = get_command(arg_string.lower())
            if not spec:
                self.cmd_log.write(f"[red]Unknown command: {arg_string}[/red]")
                return
            
            self.cmd_log.write(f"[bold cyan]Command:[/bold cyan] {spec.name}")
            self.cmd_log.write(f"[bold]Category:[/bold] {spec.category}")
            self.cmd_log.write(f"[bold]Help:[/bold] {spec.help_text}")
            
            if spec.params:
                self.cmd_log.write("[bold]Parameters:[/bold]")
                for p in spec.params:
                    req = " (Required)" if p.get("required") else f" (Default: {p.get('default')})"
                    self.cmd_log.write(f"  - [yellow]{p['name']}[/yellow]: {p.get('annotation', 'Any')}{req}")
            else:
                self.cmd_log.write("[bold]Parameters:[/bold] None")
        else:
            commands = list_commands()
            if not commands:
                self.cmd_log.write("[yellow]No commands found.[/yellow]")
                return
                
            self.cmd_log.write("[bold]Available Commands:[/bold]")
            
            # Group by category
            by_category = {}
            for c in commands:
                by_category.setdefault(c["category"], []).append(c)
                
            for cat, cmds in by_category.items():
                self.cmd_log.write(f"\n[bold cyan]--- {cat.upper()} ---[/bold cyan]")
                for c in cmds:
                    self.cmd_log.write(f"  [yellow]{c['name']}[/yellow] - {c['help']}")
            
            self.cmd_log.write("\n[dim]Type 'help <command>' for details.[/dim]")

    def _handle_bus_info(self) -> None:
        self.cmd_log.write("[bold cyan]Event Bus Info[/bold cyan]")
        
        topics = list_event_topics()
        self.cmd_log.write(f"\n[bold]Known Topics ({len(topics)}):[/bold]")
        if topics:
            for t in topics:
                self.cmd_log.write(f"  - [green]{t}[/green]")
        
        subs = list_subscriptions()
        self.cmd_log.write(f"\n[bold]Active Subscriptions ({len(subs)}):[/bold]")
        for s in subs:
            internal = "[dim](internal)[/dim] " if s.get('internal') else ""
            self.cmd_log.write(f"  - Pattern: [yellow]{s['pattern']}[/yellow], Priority: {s['priority']}, Listener: {internal}{s.get('listener', 'Unknown')}")

if __name__ == "__main__":
    app = MTTTerminal()
    app.run()
