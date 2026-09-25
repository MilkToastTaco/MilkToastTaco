"""
Quick test script for Komplex Renderer
Opens the window for 5 seconds then closes automatically
"""
import sys
import time
from pathlib import Path

# Add the game directory to the path
sys.path.insert(0, str(Path(__file__).parent.parent.parent.parent.parent))

print(f"[Test] Python path: {sys.path[:3]}")
print(f"[Test] Current directory: {Path.cwd()}")

try:
    from game.core.renderer.komplex.komplex_renderer import KomplexRenderer
    print("[Test] Successfully imported KomplexRenderer")
except Exception as e:
    print(f"[Test] Failed to import: {e}")
    import traceback
    traceback.print_exc()
    sys.exit(1)

def test_komplex():
    print("[Test] Starting Komplex Renderer test...")
    renderer = KomplexRenderer()
    
    print("[Test] Initializing...")
    if not renderer.initialize():
        print("[Test] Failed to initialize")
        return False
    
    print("[Test] Setting up...")
    if not renderer.setup():
        print("[Test] Failed to setup")
        return False
    
    print("[Test] Running for 5 seconds...")
    try:
        # Run for 5 seconds then auto-close
        start_time = time.time()
        while time.time() - start_time < 5:
            if renderer.dpg.is_dearpygui_running():
                renderer.dpg.render_dearpygui_frame()
            else:
                break
        print("[Test] Test completed successfully")
        return True
    except Exception as e:
        print(f"[Test] Error: {e}")
        import traceback
        traceback.print_exc()
        return False
    finally:
        print("[Test] Shutting down...")
        renderer.shutdown()

if __name__ == "__main__":
    try:
        success = test_komplex()
        sys.exit(0 if success else 1)
    except Exception as e:
        print(f"[Test] Unhandled error: {e}")
        import traceback
        traceback.print_exc()
        sys.exit(1)
