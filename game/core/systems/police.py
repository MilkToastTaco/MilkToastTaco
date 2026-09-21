try:
    from game.core.systems.state import get_player_stat
except ImportError:
    from state import get_player_stat


# Use absolute package import so `import game.core.systems.police`
# works regardless of CWD/sys.path. Fall back to a stub (never crash import).
try:
    from game.core.systems.orchestrator import offense_severity
except ImportError:
    def offense_severity(offense_name):
        """Fallback stub when orchestrator is unavailable."""
        print(f"WARNING: offense_severity unavailable (unknown offence '{offense_name}').")
        return None


def player_wanted_check(player_id):
    """
    Returns the players current wanted level.
    """
    return get_player_stat(player_id, "wanted_level")


def update_player_wanted_level(offense_name):
    """Look up offence severity; returns None for unknown offences."""
    severity = offense_severity(offense_name)
    if severity is None:
        return None
    return severity
