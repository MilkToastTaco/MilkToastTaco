"""
Komplex Renderer - DearPyGUI based UI for Milk Toast Taco

This module provides the main UI system for MTT using DearPyGUI.
It manages the main window and various menus (Welcome, Career, Saves, etc.).
"""

from __future__ import annotations

import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Optional


class KomplexRenderer:
    """Main DearPyGUI renderer for Milk Toast Taco"""

    def __init__(self):
        self.dpg = None
        self.context_created = False
        self.viewport = None
        self.game_version = self._load_game_version()
        self.current_menu = "welcome"  # welcome, new_career, load_career
        self.save_slots = {}  # Mock save system

    def _load_game_version(self) -> str:
        """Load game version from version.xml"""
        version_path = Path(__file__).parent.parent.parent.parent.parent / "version.xml"
        try:
            tree = ET.parse(version_path)
            root = tree.getroot()
            version = root.find("game_version")
            return version.text if version is not None else "unknown"
        except Exception:
            return "unknown"

    def _check_dearpygui(self) -> bool:
        """Check if DearPyGUI is available"""
        try:
            import dearpygui.dearpygui as dpg
            self.dpg = dpg
            return True
        except ImportError:
            print("[Komplex] DearPyGUI not installed")
            return False

    def initialize(self) -> bool:
        """Initialize DearPyGUI context and viewport"""
        if not self._check_dearpygui():
            return False

        try:
            print("[Komplex] Creating DearPyGUI context...")
            self.dpg.create_context()
            
            # Create maximized viewport
            print("[Komplex] Creating viewport...")
            self.dpg.create_viewport(
                title="Milk Toast Taco",
                width=1920,
                height=1080,
                decorated=True,
                clear_color=(30, 30, 30, 255)
            )
            
            self.context_created = True
            print("[Komplex] Initialization complete")
            return True
        except Exception as e:
            print(f"[Komplex] Failed to initialize: {e}")
            import traceback
            traceback.print_exc()
            return False

    def show_welcome_menu(self):
        """Create and show the welcome menu"""
        if not self.context_created:
            return

        with self.dpg.window(label="Welcome", tag="welcome_window", width=600, height=400, pos=(0, 0)):
            self.dpg.add_spacer(height=20)
            
            # Welcome message
            self.dpg.add_text("Welcome to Milk Toast Taco!", tag="welcome_title")
            self.dpg.add_spacer(height=10)
            self.dpg.add_text("Hope you like it.. You better... >:C", tag="welcome_subtitle")
            self.dpg.add_spacer(height=20)
            
            # Version info
            self.dpg.add_text(f"Version: {self.game_version}", tag="version_text")
            self.dpg.add_spacer(height=30)
            
            # Main menu buttons
            self.dpg.add_button(label="New Career", callback=lambda: self.show_new_career_menu(), width=200)
            self.dpg.add_spacer(height=10)
            self.dpg.add_button(label="Load Career", callback=lambda: self.show_load_career_menu(), width=200)
            self.dpg.add_spacer(height=10)
            
            # Greyed out options
            self.dpg.add_button(label="Sandbox (Coming Soon)", enabled=False, width=200)
            self.dpg.add_spacer(height=10)
            self.dpg.add_button(label="Military (Coming Soon)", enabled=False, width=200)
            self.dpg.add_spacer(height=10)
            self.dpg.add_button(label="Multiplayer (Coming Soon)", enabled=False, width=200)
            self.dpg.add_spacer(height=10)
            
            self.dpg.add_button(label="Exit", callback=lambda: self.shutdown(), width=200)

    def show_new_career_menu(self):
        """Show menu for creating a new career"""
        if not self.context_created:
            return

        # Hide welcome window
        if self.dpg.does_item_exist("welcome_window"):
            self.dpg.hide_item("welcome_window")

        with self.dpg.window(label="New Career", tag="new_career_window", width=600, height=400, pos=(0, 0)):
            self.dpg.add_spacer(height=20)
            self.dpg.add_text("Create New Career", tag="new_career_title")
            self.dpg.add_spacer(height=20)
            self.dpg.add_text("Select an empty save slot:", tag="new_career_subtitle")
            self.dpg.add_spacer(height=20)
            
            # Mock save slots
            for i in range(1, 6):
                slot_name = f"save_slot_{i}"
                is_empty = slot_name not in self.save_slots
                label = f"Slot {i} - {'Empty' if is_empty else 'Occupied'}"
                self.dpg.add_button(
                    label=label,
                    callback=lambda s=slot_name: self.create_save(s),
                    enabled=is_empty,
                    width=400
                )
                self.dpg.add_spacer(height=10)
            
            self.dpg.add_spacer(height=20)
            self.dpg.add_button(label="Back", callback=lambda: self.back_to_welcome(), width=200)

    def show_load_career_menu(self):
        """Show menu for loading an existing career"""
        if not self.context_created:
            return

        # Hide welcome window
        if self.dpg.does_item_exist("welcome_window"):
            self.dpg.hide_item("welcome_window")

        with self.dpg.window(label="Load Career", tag="load_career_window", width=600, height=400, pos=(0, 0)):
            self.dpg.add_spacer(height=20)
            self.dpg.add_text("Load Career", tag="load_career_title")
            self.dpg.add_spacer(height=20)
            self.dpg.add_text("Select a save slot to load:", tag="load_career_subtitle")
            self.dpg.add_spacer(height=20)
            
            # Show only occupied slots
            has_saves = False
            for i in range(1, 6):
                slot_name = f"save_slot_{i}"
                if slot_name in self.save_slots:
                    has_saves = True
                    save_info = self.save_slots[slot_name]
                    label = f"Slot {i} - {save_info}"
                    self.dpg.add_button(
                        label=label,
                        callback=lambda s=slot_name: self.load_save(s),
                        width=400
                    )
                    self.dpg.add_spacer(height=10)
            
            if not has_saves:
                self.dpg.add_text("No saves found! Create a new career first.")
            
            self.dpg.add_spacer(height=20)
            self.dpg.add_button(label="Back", callback=lambda: self.back_to_welcome(), width=200)

    def create_save(self, slot_name: str):
        """Create a new save in the specified slot (mock)"""
        self.save_slots[slot_name] = f"Career - {self.game_version}"
        print(f"[Komplex] Created save in {slot_name}")
        self.back_to_welcome()

    def load_save(self, slot_name: str):
        """Load a save from the specified slot (mock)"""
        print(f"[Komplex] Loading save from {slot_name}: {self.save_slots[slot_name]}")
        # TODO: Implement actual save loading
        self.back_to_welcome()

    def back_to_welcome(self):
        """Return to welcome menu"""
        # Hide current menu
        if self.dpg.does_item_exist("new_career_window"):
            self.dpg.delete_item("new_career_window")
        if self.dpg.does_item_exist("load_career_window"):
            self.dpg.delete_item("load_career_window")
        
        # Show welcome menu
        if not self.dpg.does_item_exist("welcome_window"):
            self.show_welcome_menu()
        else:
            self.dpg.show_item("welcome_window")

    def setup(self):
        """Setup DearPyGUI and show initial menu"""
        if not self.context_created:
            return False

        try:
            self.dpg.setup_dearpygui()
            self.show_welcome_menu()
            print("[Komplex] Window setup complete")
            return True
        except Exception as e:
            print(f"[Komplex] Failed to setup: {e}")
            import traceback
            traceback.print_exc()
            return False

    def run(self):
        """Main render loop"""
        if not self.context_created:
            return

        try:
            self.dpg.show_viewport()
            self.dpg.maximize_viewport()
            while self.dpg.is_dearpygui_running():
                self.dpg.render_dearpygui_frame()
        except Exception as e:
            print(f"[Komplex] Error in render loop: {e}")
            import traceback
            traceback.print_exc()

    def shutdown(self):
        """Cleanup and shutdown"""
        if self.dpg and self.context_created:
            try:
                self.dpg.destroy_context()
            except Exception:
                pass
            self.context_created = False


def main():
    """Entry point for testing Komplex Renderer"""
    print("[Komplex] Starting Komplex Renderer...")
    renderer = KomplexRenderer()
    
    print("[Komplex] Initializing...")
    if not renderer.initialize():
        print("Failed to initialize Komplex Renderer")
        return
    
    print("[Komplex] Setting up...")
    if not renderer.setup():
        print("Failed to setup Komplex Renderer")
        return
    
    print("[Komplex] Running...")
    try:
        renderer.run()
    except KeyboardInterrupt:
        print("[Komplex] Interrupted")
    finally:
        print("[Komplex] Shutting down...")
        renderer.shutdown()


if __name__ == "__main__":
    main()
