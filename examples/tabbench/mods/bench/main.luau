-- The tab strip and the selected tab's terminal. The driver provider says
-- which tab shows (`app.driver.tab`); a click on a tab switches by hand.
-- Each tab is the `pane` mod mounted with an id of its own.

type State = { picked: number? }

local function tab_id(index: number): string
	return `t{index}`
end

return mod<<State>> {
	region = "main",

	init = function(previous)
		return previous or { picked = nil :: number? }
	end,

	update = function(state, msg)
		if typeof(msg) == "table" and msg.pick then
			state.picked = msg.pick
		end
	end,

	view = function(state, app)
		local driver: any = (app :: any).driver or {}
		local count: number = driver.tabs or 10
		-- The driver's choice wins while it runs; a click shows a tab after.
		local selected: number = if driver.phase and driver.phase ~= "done"
			then driver.tab or 1
			else state.picked or driver.tab or 1
		local tabs: { any } = {}
		for index = 1, count do
			table.insert(tabs, ui.button {
				`{index}`,
				msg = { pick = index },
				variant = if index == selected then "primary" else "ghost",
			})
		end
		local status = if driver.phase
			then `{driver.phase} · {driver.note or ""}`
			else "waiting for the driver"
		return ui.column {
			grow = true,
			ui.row {
				gap = "small",
				padding = "small",
				align = "center",
				table.unpack(tabs),
			},
			ui.row {
				padding = "small",
				ui.text { status, size = "small", tone = "muted" },
			},
			ui.mount {
				"pane",
				id = tab_id(selected),
				props = { backend = driver.backend or "auto" },
			},
		}
	end,
}
