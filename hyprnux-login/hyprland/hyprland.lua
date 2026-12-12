-- hyprnux-login: base login Hyprland config, loaded by
-- /run/hyprnux-login/hyprland.lua's dofile() after render-config has
-- registered the sentinel bind and the keyboard (see docs/hyprnux-login.md,
-- "The login compositor"). No user binds, no XWayland, no exec beyond
-- greeter-ui.

hl.monitor({ output = "", mode = "preferred", position = "auto", scale = "auto" })

-- An output with no physical size (virtual, headless, some adapters and
-- projectors) makes "auto" pick 2: it gets scale 1 instead, as on the
-- desktop. Hyprland reads this file before it opens any output, and the
-- login never reloads it, so every output comes through monitor.added.
hl.on("monitor.added", function(m)
    if m.physical_width == 0 and m.physical_height == 0 then
        hl.monitor({ output = m.name, scale = 1 })
    end
end)

hl.config({
    misc = {
        -- The Plymouth splash colour (#080A1E): the first frame is not grey.
        background_color = "rgba(080A1EFF)",
        disable_hyprland_logo = true,
        disable_splash_rendering = true,
        disable_watchdog_warning = true,
        disable_scale_notification = true,
        disable_autoreload = true,
        key_press_enables_dpms = true,
        mouse_move_enables_dpms = true,
    },
    ecosystem = {
        no_update_news = true,
        no_donation_nag = true,
    },
    xwayland = {
        enabled = false,
    },
    debug = {
        suppress_errors = true,
        enable_stdout_logs = true,
    },
})

hl.on("hyprland.start", function()
    hl.exec_cmd("/usr/lib/hyprnux-login/greeter-ui")
end)
