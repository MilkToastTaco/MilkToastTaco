"""
Test Komplex Renderer initialization without opening the window
"""
import sys
from pathlib import Path

# Add project root to path
project_root = Path(__file__).parent
sys.path.insert(0, str(project_root))

print(f"Project root: {project_root}")

try:
    from game.core.renderer.komplex.komplex_renderer import KomplexRenderer
    print("[OK] Successfully imported KomplexRenderer")
except Exception as e:
    print(f"[FAIL] Failed to import: {e}")
    import traceback
    traceback.print_exc()
    sys.exit(1)

print("\nCreating renderer instance...")
renderer = KomplexRenderer()
print(f"[OK] Game version loaded: {renderer.game_version}")

print("\nInitializing DearPyGUI...")
if not renderer.initialize():
    print("[FAIL] Failed to initialize")
    sys.exit(1)
print("[OK] DearPyGUI initialized successfully")

print("\nSetting up UI...")
if not renderer.setup():
    print("[FAIL] Failed to setup")
    sys.exit(1)
print("[OK] UI setup complete")

print("\n[OK] All initialization tests passed!")
print("Note: The window is created but not shown. Use test_komplex_simple.py to open the actual window.")

print("\nCleaning up...")
renderer.shutdown()
print("[OK] Shutdown complete")
