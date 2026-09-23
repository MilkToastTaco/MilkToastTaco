"""
Simple test for Komplex Renderer from project root
"""
import sys
from pathlib import Path

# Add project root to path
project_root = Path(__file__).parent
sys.path.insert(0, str(project_root))

print(f"Project root: {project_root}")
print(f"Python path: {sys.path[:3]}")

try:
    from game.core.renderer.komplex.komplex_renderer import KomplexRenderer
    print("Successfully imported KomplexRenderer")
except Exception as e:
    print(f"Failed to import: {e}")
    import traceback
    traceback.print_exc()
    sys.exit(1)

print("Creating renderer instance...")
renderer = KomplexRenderer()

print("Initializing...")
if not renderer.initialize():
    print("Failed to initialize")
    sys.exit(1)

print("Setting up...")
if not renderer.setup():
    print("Failed to setup")
    sys.exit(1)

print("Running (window should appear)...")
try:
    renderer.run()
except KeyboardInterrupt:
    print("Interrupted")
finally:
    print("Shutting down...")
    renderer.shutdown()
