-- The body of Riptide's Create dialog: the file or folder to share, the
-- trackers (a blank line between tiers), private and the `source` tag
-- private trackers ask for, and whether to seed it at once from where it
-- is. While the torrent is hashed it shows how far along it is; then where
-- the .torrent went and its info hash. Its controls send to the mod
-- drawing it (`to`), which keeps what is being typed.

local checkbox = use "checkbox"
local copy_field = use "copy-field"
local dropdown = use "dropdown"
local form_grid = use "form-grid"
local notice = use "notice"
local progress = use "progress"

type Props = {
	source: string,
	trackers: string,
	private: boolean,
	tag: string,
	comment: string,
	seed: boolean,
	category: string,
	category_open: boolean?,
	categories: { any }?,
	-- `app.torrent.creating`: the creation under way or just done.
	creating: any,
	to: string?,
}

return component {
	title = "Riptide Create",
	category = "Riptide",
	icon = "square-pen",
	description = "Riptide's torrent creator: source, trackers, private flag, source tag, progress.",
	example = {
		source = "/Volumes/Seed/Prelinger Archives 1950s",
		trackers = "https://archivo.example/announce/••••••",
		private = true,
		tag = "ARCHIVO",
		comment = "",
		seed = true,
		category = "Archive",
		categories = { { id = "Archive", label = "Archive" } },
	},

	build = function(props: Props)
		local to = props.to
		local creating = props.creating
		if creating and not creating.finished then
			return ui.column {
				gap = "normal",
				ui.text { `Hashing {creating.name}`, weight = "semibold" },
				progress { value = creating.progress, detail = creating.detail, width = 480 },
				ui.text { "Every piece of every file is read once; a big folder takes a few minutes.", tone = "muted", size = "small" },
			}
		end
		if creating and creating.finished then
			if creating.error then
				return notice { tone = "danger", title = "The torrent wasn't created", text = creating.error }
			end
			return ui.column {
				gap = "normal",
				notice {
					tone = "success",
					title = `{creating.name} is ready`,
					text = props.seed and "It is being added to seed from where its files are, with no check needed." or "Upload the .torrent to your tracker, then add it here to seed.",
				},
				copy_field { label = "The .torrent", text = creating.output },
				copy_field { label = "Info hash", text = creating.hash or "" },
			}
		end

		local categories: { any } = { { id = "", label = "None" } }
		for _, item in props.categories or {} do
			if item.id ~= "" then
				table.insert(categories, { id = item.id, label = item.label })
			end
		end
		return form_grid {
			label_width = 110,
			rows = {
				{
					label = "Share",
					control = ui.row {
						gap = "small",
						align = "center",
						ui.text { props.source ~= "" and props.source or "Nothing chosen yet", tone = if props.source ~= "" then nil else "muted", truncate = true, style = { font = "mono" } },
						ui.spacer(),
						ui.button { "File…", icon = "file", small = true, variant = "outline", msg = "create-pick-file", to = to },
						ui.button { "Folder…", icon = "folder", small = true, variant = "outline", msg = "create-pick-folder", to = to },
					},
				},
				{
					label = "Trackers",
					control = ui.input {
						id = "riptide-create-trackers",
						value = props.trackers,
						multiline = true,
						rows = 3,
						max_rows = 8,
						mono = true,
						placeholder = "Your tracker's announce URL, with your passkey",
						change = "create-trackers",
						to = to,
					},
					hint = "One a line; a blank line starts the next tier",
				},
				{
					label = "Source tag",
					control = ui.input { id = "riptide-create-tag", value = props.tag, placeholder = "e.g. the tracker's short name", change = "create-tag", width = 220, to = to },
					hint = "Private trackers often ask for it; it gives each tracker its own info hash",
				},
				{
					label = "Comment",
					control = ui.input { id = "riptide-create-comment", value = props.comment, change = "create-comment", grow = true, to = to },
				},
				{
					label = "Options",
					control = ui.column {
						gap = "small",
						checkbox {
							label = "Private",
							description = "No DHT, PeX or local discovery: only the tracker hands out peers",
							checked = props.private,
							msg = "create-private",
							to = to,
						},
						checkbox { label = "Seed it now, from where it is", checked = props.seed, msg = "create-seed", to = to },
					},
				},
				props.seed and {
					label = "Category",
					control = dropdown {
						icon = "folder",
						options = categories,
						selected = props.category,
						value = props.category == "" and "None" or props.category,
						open = props.category_open,
						toggle = "create-category-menu",
						dismiss = "create-category-close",
						event = "create_category",
						trigger_width = 220,
						to = to,
					},
				} or nil,
			},
		}
	end,
}
