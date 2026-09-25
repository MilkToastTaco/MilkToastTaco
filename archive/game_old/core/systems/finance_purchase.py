# Absolute import so package imports work regardless of CWD/sys.path.
try:
    from game.core.systems.orchestrator import (
        devmode,
        debug_mode,
        request_player_input,
        warning,
        InputCancelled,
    )
except ImportError:
    # Fallback stubs so importing this module never crashes on missing orchestrator.
    devmode = False
    debug_mode = False

    class InputCancelled(Exception):
        """Fallback so `except InputCancelled` still works without orchestrator."""

        def __init__(self, reason: str = "cancel"):
            super().__init__(f"Input cancelled ({reason})")
            self.reason = reason

    def request_player_input(text="", input_type="string", **kwargs):
        raise RuntimeError("orchestrator.request_player_input unavailable")

    def warning(*a, **k):
        pass


def financepurchase(player_id, financed_item, item_value, item_name, repayment_period):
    """Confirm a finance plan; returns the repayment period, or None if cancelled.

    Typing abort/cancel/cancle at any prompt aborts the flow (InputCancelled)
    and this returns None so callers can distinguish cancel from confirm/deny.
    """
    try:
        return _financepurchase_impl(
            player_id, financed_item, item_value, item_name, repayment_period
        )
    except InputCancelled as exc:
        warning(f"Finance cancelled ({exc.reason}). Action aborted.")
        return None


def _financepurchase_impl(player_id, financed_item, item_value, item_name, repayment_period):
    repayment_period_not_specified = repayment_period is None

    if repayment_period_not_specified:  # Ask user to specify
        repayment_period = request_player_input(
            "How long of a Repayment Period would you like? (1-12 months): ",
            input_type="int",
            min_value=1,
            max_value=12,
            allow_cancel=True,
        )
    else:  # Repayment period already specified - validate and confirm
        if not isinstance(repayment_period, int) or not 1 <= repayment_period <= 12:
            warning(f"Invalid repayment_period {repayment_period}, must be 1-12. Asking player to specify.")
            repayment_period = request_player_input(
                "How long of a Repayment Period would you like? (1-12 months): ",
                input_type="int",
                min_value=1,
                max_value=12,
                allow_cancel=True,
            )
        else:
            confirmed = request_player_input(
                f"Are you sure you would like to Finance {item_name}, worth {item_value}, over a period of {repayment_period} months? (yes/no): ",
                input_type="bool",
                allow_cancel=True,
            )
            if not confirmed:
                # Re-ask for period if not confirmed
                repayment_period = request_player_input(
                    "How long of a Repayment Period would you like? (1-12 months): ",
                    input_type="int",
                    min_value=1,
                    max_value=12,
                    allow_cancel=True,
                )

    if debug_mode:
        print(f"DEBUG: finance requested by player {player_id}, For item {item_name}, with value {item_value}, over repayment period {repayment_period}.")

    return repayment_period
