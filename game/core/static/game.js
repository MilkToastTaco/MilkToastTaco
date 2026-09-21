// MilkToastTaco - Play stage (game.js)
// Makes the Play button actually do something: spins Mr. Dino round and
// round using PixiJS (vendored offline at vendor/pixi.min.js — no CDNs, so
// the game still works fully offline and straight from file://).
//
// If PixiJS is missing/broken for any reason, it falls back to a plain
// Canvas 2D spinner, and if THAT fails it says so on the status line.
// Something always happens when you press Start Game. :D
//
// Zero dependencies of its own; works as a classic <script> (no modules,
// so file:// has no CORS complaints). In Node, module.exports is set so
// the pure bits can be smoke-tested.

(function (global) {
    "use strict";

    // Radians per tick/frame. Pixi ticks ~60/s, canvas fallback uses rAF.
    var PIXI_SPIN = 0.03;
    var CANVAS_SPIN = 0.05;

    // The currently-running session (stopped before a new one starts, so
    // hammering Start Game never stacks spinners).
    var current = null;

    // Pure spin math, exported for tests: next angle after one step.
    function stepAngle(angle, delta, speed) {
        return angle + delta * speed;
    }

    // Write a one-line status for the player (never throws — statusEl is
    // optional and the game must not die over a missing <p>).
    function setStatus(statusEl, msg) {
        try {
            if (statusEl) statusEl.textContent = msg;
        } catch (err) {
            if (global.console && global.console.error) {
                global.console.error("[mtt-game] status failed:", err);
            }
        }
    }

    // Empty the stage view (canvases/views from a previous run).
    function clearView(viewEl) {
        while (viewEl.firstChild) viewEl.removeChild(viewEl.firstChild);
    }

    // PixiJS path: real spinning Mr. Dino sprite. Throws on any problem so
    // start() can drop down to the canvas fallback. Returns a MUTABLE
    // session: if WebGL dies mid-run (webglcontextlost freezes Pixi's ticker
    // and leaves a stuck frame behind), the session swaps itself to the
    // canvas fallback in place, so MttGame.stop() keeps working.
    function startPixi(viewEl, statusEl, opts) {
        var PIXI = opts.PIXI;
        // Pixi v7 UMD: Application + Sprite.from + ticker. Duck-typed so a
        // future Pixi (or a stub in tests) just needs the same surface.
        var app = new PIXI.Application({
            width: opts.width,
            height: opts.height,
            background: "#1e1e1e",
        });
        viewEl.appendChild(app.view);

        var sprite = PIXI.Sprite.from(opts.dinoUrl);
        sprite.anchor.set(0.5);
        sprite.x = opts.width / 2;
        sprite.y = opts.height / 2;

        // Sane size from the very first frame (the real 663x713 dino at 70%
        // of a 480x360 stage ~= 0.45). fit() refines it once the texture
        // reports its true size — never a fullscreen orange crop.
        sprite.baseScale = 0.45;
        sprite.scale.set(0.45);

        // Refit the dino once the texture is ready (attrs -> true size).
        var fitted = false;
        function fit() {
            if (fitted || !sprite.width || !sprite.height) return;
            fitted = true;
            var s = Math.min((opts.width * 0.7) / sprite.width, (opts.height * 0.7) / sprite.height);
            sprite.baseScale = s;
            sprite.scale.set(s);
        }
        fit();
        try {
            var bt = sprite.texture && sprite.texture.baseTexture;
            if (bt && typeof bt.on === "function") bt.on("loaded", fit);
        } catch (err) { /* texture events are best-effort; fit() already tried */ }

        app.stage.addChild(sprite);
        app.ticker.add(function (delta) {
            sprite.rotation = stepAngle(sprite.rotation, delta, PIXI_SPIN);
            fit(); // late texture? fit as soon as it has size.
            // Gentle happy pulse on top of the spin.
            var t = app.ticker.lastTime || 0;
            sprite.scale.set(sprite.baseScale * (1 + 0.05 * Math.sin(t / 300)));
        });

        // Mutable session: stop() always hits the CURRENT renderer.
        var session = {
            mode: "pixi",
            _impl: null,
            stop: function () {
                try { session._impl.stop(); } catch (err) { /* already gone */ }
                clearView(viewEl);
            },
        };
        session._impl = {
            stop: function () {
                try { app.destroy(true); } catch (err) { /* already gone */ }
            },
        };
        // A lost WebGL context freezes Pixi mid-frame (a stuck orange crop
        // is exactly what that looks like). Catch it and swap renderers.
        var pixiDead = false;
        function killPixi(reason) {
            if (pixiDead) return;
            pixiDead = true;
            try { app.destroy(true); } catch (err) { /* already gone */ }
            if (global.console && global.console.error) {
                global.console.error("[mtt-game] " + reason + ", swapping to canvas fallback");
            }
            try {
                clearView(viewEl);
                session._impl = startCanvas(viewEl, statusEl, opts);
                session.mode = "canvas";
            } catch (err) {
                setStatus(statusEl, "The game exploded... try again? :D");
                session._impl = { stop: function () {} };
                session.mode = "error";
            }
        }
        try {
            if (app.view && typeof app.view.addEventListener === "function") {
                app.view.addEventListener("webglcontextlost", function (e) {
                    try { if (e && e.preventDefault) e.preventDefault(); } catch (x) { /* noop */ }
                    killPixi("WebGL context lost");
                }, false);
            }
        } catch (err) { /* listener is best-effort */ }

        setStatus(statusEl, "Mr. Dino is SPINNING (PixiJS) :D");
        return session;
    }

    // Canvas 2D fallback: same spinning dino, no Pixi needed. If the dino
    // image itself won't load, spins an orange "MTT" blob instead — the
    // show always goes on.
    function startCanvas(viewEl, statusEl, opts) {
        var doc = opts.doc;
        var canvas = doc.createElement("canvas");
        canvas.width = opts.width;
        canvas.height = opts.height;
        viewEl.appendChild(canvas);
        var ctx = canvas.getContext("2d");
        if (!ctx) throw new Error("2d context unavailable");

        var raf = opts.raf;
        var caf = opts.caf;
        var angle = 0;
        var img = null;
        var imgOk = false;
        var running = true;

        try {
            img = new opts.Image();
            img.onload = function () { imgOk = true; };
            img.onerror = function () { imgOk = false; };
            img.src = opts.dinoUrl;
        } catch (err) { imgOk = false; }

        function drawTacoBlob() {
            // Emergency dino: orange circle, top hat, MTT. Still spins. :D
            ctx.save();
            ctx.translate(opts.width / 2, opts.height / 2);
            ctx.rotate(angle);
            ctx.fillStyle = "#FF5D00";
            ctx.beginPath();
            ctx.arc(0, 0, 70, 0, Math.PI * 2);
            ctx.fill();
            ctx.fillStyle = "#222";
            ctx.fillRect(-45, -95, 90, 22); // tiny top hat, as is tradition
            ctx.fillStyle = "#fff";
            ctx.font = "bold 36px sans-serif";
            ctx.textAlign = "center";
            ctx.textBaseline = "middle";
            ctx.fillText("MTT", 0, 0);
            ctx.restore();
        }

        function frame() {
            if (!running) return;
            angle = stepAngle(angle, 1, CANVAS_SPIN);
            ctx.clearRect(0, 0, opts.width, opts.height);
            if (imgOk && img && img.width) {
                var s = Math.min((opts.width * 0.7) / img.width, (opts.height * 0.7) / img.height);
                ctx.save();
                ctx.translate(opts.width / 2, opts.height / 2);
                ctx.rotate(angle);
                ctx.drawImage(img, (-img.width * s) / 2, (-img.height * s) / 2, img.width * s, img.height * s);
                ctx.restore();
            } else {
                drawTacoBlob();
            }
            raf(frame);
        }
        frame();

        setStatus(statusEl, "Mr. Dino is SPINNING (canvas fallback — PixiJS unavailable) :D");
        return {
            mode: "canvas",
            stop: function () {
                running = false;
                try { if (caf) caf(0); } catch (err) { /* best-effort */ }
                clearView(viewEl);
            },
        };
    }

    var MttGame = {
        stepAngle: stepAngle,

        // Spin up the stage. viewEl holds the canvas, statusEl gets the
        // one-line status. opts overrides for tests; normally only dinoUrl
        // matters. Returns { mode, stop }. Never throws — worst case it
        // reports the failure on the status line.
        start: function (viewEl, statusEl, opts) {
            opts = opts || {};
            var w = global.window || global;
            var d = opts.doc || (global.document || null);
            var deps = {
                PIXI: opts.PIXI !== undefined ? opts.PIXI : w.PIXI,
                doc: d,
                raf: opts.raf || function (fn) { return (w.requestAnimationFrame || function (f) { return setTimeout(f, 16); })(fn); },
                caf: opts.caf || w.cancelAnimationFrame || clearTimeout,
                Image: opts.Image || w.Image,
                dinoUrl: opts.dinoUrl || "../assets/logos/woofworks_logo1.png",
                width: opts.width || 480,
                height: opts.height || 360,
                // forceCanvas:true skips Pixi entirely (handy if a machine
                // keeps losing its WebGL context). Auto-swap on context loss
                // still applies when Pixi is attempted.
                forceCanvas: opts.forceCanvas === true,
            };
            MttGame.stop();
            try {
                clearView(viewEl);
            } catch (err) {
                setStatus(statusEl, "No stage to play on... something is very broken lol :D");
                return { mode: "error", stop: function () {} };
            }
            // Pixi first (the real deal), unless forced to canvas...
            if (!deps.forceCanvas && deps.PIXI && deps.PIXI.Application && deps.PIXI.Sprite) {
                try {
                    current = startPixi(viewEl, statusEl, deps);
                    return current;
                } catch (err) {
                    if (global.console && global.console.error) {
                        global.console.error("[mtt-game] Pixi failed, falling back to canvas:", err);
                    }
                    try { clearView(viewEl); } catch (e) { /* keep going to fallback */ }
                }
            }
            // ...canvas when Pixi is missing/broken...
            if (deps.doc) {
                try {
                    current = startCanvas(viewEl, statusEl, deps);
                    return current;
                } catch (err) {
                    if (global.console && global.console.error) {
                        global.console.error("[mtt-game] canvas fallback failed:", err);
                    }
                }
            }
            // ...sad trombone when nothing renders.
            setStatus(statusEl, "Could not start the game... nothing to draw with :(");
            current = { mode: "error", stop: function () {} };
            return current;
        },

        // Stop whatever is spinning (safe to call with nothing running).
        stop: function () {
            if (current) {
                try { current.stop(); } catch (err) { /* already gone */ }
                current = null;
            }
        },
    };

    // Export: browser global for the classic <script> tag, module.exports
    // so Node can smoke-test the logic with stubs.
    if (typeof module !== "undefined" && module.exports) {
        module.exports = MttGame;
    } else {
        global.MttGame = MttGame;
    }
})(typeof window !== "undefined" ? window : globalThis);
