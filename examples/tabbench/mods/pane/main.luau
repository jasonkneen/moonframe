-- One tab's terminal, mounted once per tab (`pane#t1` ... `pane#t10`), so
-- each tab has its own shell and the bench is not held to a mod's limit of
-- terminals. Only the selected tab is drawn, as in a tabbed workspace.
type Props = { backend: string? }

return mod<<{}>> {
	init = function()
		return {}
	end,

	view = function(_state, _app, props: Props?)
		local backend = if props then props.backend else nil
		return ui.column {
			grow = true,
			ui.terminal { id = "shell", backend = (backend or "auto") :: any },
		}
	end,
}
