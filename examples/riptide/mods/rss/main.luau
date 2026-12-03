-- The RSS page: feeds on the left with their unread counts, the chosen
-- feed's articles (Download adds one), and the auto-download rules, each
-- with what a title must and must not hold and the category it lands in.
-- qBittorrent keeps and runs all of it, so rules keep downloading while
-- Riptide is closed.

local checkbox = use "checkbox"
local dropdown = use "dropdown"
local empty_state = use "empty-state"
local error_state = use "error-state"
local form_grid = use "form-grid"
local icon_button = use "icon-button"
local loading = use "loading"
local section = use "section"
local switch = use "switch"

type Rule = {
	name: string,
	enabled: boolean,
	must: string,
	must_not: string,
	regex: boolean,
	category: string,
	-- Not edited here, but kept: qBittorrent's episode filter.
	episodes: string?,
	feeds: { string },
}

type State = {
	feed: string?,
	url: string,
	editing: Rule?,
	category_open: boolean,
}

local PROVIDER = "provider:torrent"

local function blank_rule(): Rule
	return { name = "", enabled = true, must = "", must_not = "", regex = false, category = "", feeds = {} }
end

local function feeds_column(state: State, rss: any)
	local rows: { [any]: any } = { gap = "none", grow = true, scroll = true }
	for _, feed in rss.feeds or {} do
		table.insert(rows, ui.item {
			feed.title,
			detail = feed.error and "error" or (feed.loading and "loading…" or nil),
			badge = feed.unread > 0 and tostring(feed.unread) or nil,
			selected = state.feed == feed.path,
			msg = { feed = feed.path },
		})
	end
	return ui.column {
		width = 260,
		gap = "small",
		style = { padding = 12 },
		ui.row {
			align = "center",
			ui.text { "Feeds", weight = "semibold" },
			ui.spacer(),
			switch { label = "On", small = true, on = rss.fetching and rss.downloading, msg = { rss_enable = not (rss.fetching and rss.downloading) }, to = PROVIDER },
		},
		ui.row {
			gap = "small",
			ui.input { id = "riptide-rss-url", value = state.url, placeholder = "Feed URL", grow = true, change = "url", submit = "add-feed" },
			icon_button { icon = "plus", tooltip = "Add the feed", size = "small", msg = "add-feed" },
		},
		#rows > 0 and ui.column(rows) or ui.text { "No feeds yet", tone = "muted", size = "small" },
	}
end

local function articles_column(state: State, rss: any)
	local chosen
	for _, feed in rss.feeds or {} do
		if feed.path == state.feed then
			chosen = feed
		end
	end
	if not chosen then
		return ui.column { grow = true, empty_state { icon = "inbox", title = "Pick a feed", message = "Its newest articles show here." } }
	end
	local rows: { [any]: any } = { gap = "none", grow = true, scroll = true }
	for _, article in chosen.articles do
		table.insert(rows, ui.row {
			gap = "normal",
			align = "center",
			style = { padding = { 6, 8 } },
			ui.column {
				grow = true,
				gap = "none",
				ui.text { article.title, truncate = true, weight = if article.read then "normal" else "semibold" },
				ui.text { article.date, size = "small", tone = "muted" },
			},
			article.downloadable and ui.button {
				"Download",
				icon = "download",
				small = true,
				variant = "outline",
				msg = { rss_download = { feed = chosen.path, id = article.id } },
				to = PROVIDER,
			} or nil,
		})
	end
	return ui.column {
		grow = true,
		gap = "small",
		style = { padding = 12 },
		ui.row {
			align = "center",
			gap = "small",
			ui.text { chosen.title, weight = "semibold", truncate = true },
			ui.spacer(),
			icon_button { icon = "refresh-cw", tooltip = "Fetch it now", size = "small", msg = { rss_refresh = chosen.path }, to = PROVIDER },
			icon_button { icon = "trash-2", tooltip = "Remove the feed", size = "small", tone = "danger", msg = { rss_remove = chosen.path }, to = PROVIDER },
		},
		#rows > 0 and ui.column(rows) or ui.text { "No articles yet", tone = "muted" },
	}
end

local function rule_editor(state: State, rss: any, categories: { any })
	local rule = state.editing :: Rule
	local feeds: { [any]: any } = { gap = "small" }
	for _, feed in rss.feeds or {} do
		table.insert(feeds, checkbox { label = feed.title, checked = table.find(rule.feeds, feed.path) ~= nil, msg = { rule_feed = feed.path } })
	end
	local options: { any } = { { id = "", label = "None" } }
	for _, item in categories do
		if item.id ~= "" then
			table.insert(options, { id = item.id, label = item.label })
		end
	end
	return ui.column {
		gap = "normal",
		form_grid {
			label_width = 110,
			rows = {
				{ label = "Name", control = ui.input { id = "riptide-rule-name", value = rule.name, change = "rule-name", grow = true } },
				{
					label = "Must hold",
					control = ui.input { id = "riptide-rule-must", value = rule.must, change = "rule-must", mono = true, grow = true, placeholder = "debian netinst" },
					hint = rule.regex and "A regular expression" or "Every word, in any order; | between alternatives",
				},
				{ label = "Must not hold", control = ui.input { id = "riptide-rule-not", value = rule.must_not, change = "rule-not", mono = true, grow = true } },
				{
					label = "Category",
					control = dropdown {
						icon = "folder",
						options = options,
						selected = rule.category,
						value = rule.category == "" and "None" or rule.category,
						open = state.category_open,
						toggle = "rule-category-menu",
						dismiss = "rule-category-close",
						event = "rule_category",
						trigger_width = 200,
					},
				},
				{
					label = "Options",
					control = ui.column {
						gap = "small",
						checkbox { label = "Regular expressions", checked = rule.regex, msg = "rule-regex" },
						checkbox { label = "On", checked = rule.enabled, msg = "rule-enabled" },
					},
				},
				{ label = "Feeds", control = ui.column(feeds) },
			},
		},
		ui.row {
			gap = "small",
			ui.button { "Save rule", small = true, variant = "primary", msg = "rule-save", disabled = rule.name == "" },
			ui.button { "Cancel", small = true, variant = "ghost", msg = "rule-cancel" },
		},
	}
end

local function rules_column(state: State, rss: any, categories: { any })
	local rows: { [any]: any } = { gap = "none" }
	for _, rule in rss.rules or {} do
		local words = rule.must ~= "" and rule.must or "anything"
		table.insert(rows, ui.row {
			gap = "small",
			align = "center",
			style = { padding = { 6, 4 } },
			msg = { edit_rule = rule },
			ui.icon { rule.enabled and "circle-check" or "circle-pause", tone = if rule.enabled then "success" else "muted" },
			ui.column {
				grow = true,
				gap = "none",
				ui.text { rule.name, weight = "medium", truncate = true },
				ui.text { `{words}{rule.category ~= "" and " → " .. rule.category or ""}`, size = "small", tone = "muted", truncate = true },
			},
			icon_button { icon = "trash-2", tooltip = "Remove the rule", size = "small", tone = "danger", msg = { rss_remove_rule = rule.name }, to = PROVIDER },
		})
	end
	return ui.column {
		width = 380,
		gap = "normal",
		scroll = true,
		style = { padding = 12 },
		section {
			title = "Download rules",
			state.editing and rule_editor(state, rss, categories) or ui.column {
				gap = "small",
				#rows > 0 and ui.column(rows) or ui.text { "No rules: articles are only listed.", tone = "muted", size = "small" },
				ui.button { "New rule", icon = "plus", small = true, variant = "outline", msg = "rule-new" },
			},
		},
	}
end

return mod<<State>> {
	region = "rss",
	title = "RSS",

	init = function(previous)
		return { feed = previous and previous.feed or nil, url = "", editing = nil, category_open = false }
	end,

	update = function(state, msg)
		local rule = state.editing
		if type(msg) == "table" then
			if msg.feed then
				state.feed = msg.feed
			elseif msg.msg == "url" then
				state.url = msg.value or ""
			elseif msg.edit_rule then
				local existing = msg.edit_rule
				state.editing = {
					name = existing.name,
					enabled = existing.enabled,
					must = existing.must,
					must_not = existing.must_not,
					regex = existing.regex,
					category = existing.category,
					episodes = existing.episodes,
					feeds = table.clone(existing.feeds or {}),
				}
			elseif rule and msg.msg == "rule-name" then
				rule.name = msg.value or ""
			elseif rule and msg.msg == "rule-must" then
				rule.must = msg.value or ""
			elseif rule and msg.msg == "rule-not" then
				rule.must_not = msg.value or ""
			elseif rule and msg.rule_category ~= nil then
				rule.category = msg.rule_category
				state.category_open = false
			elseif rule and msg.rule_feed then
				local at = table.find(rule.feeds, msg.rule_feed)
				if at then
					table.remove(rule.feeds, at)
				else
					table.insert(rule.feeds, msg.rule_feed)
				end
			end
			return state
		end
		if msg == "add-feed" and state.url ~= "" then
			local url = state.url
			state.url = ""
			return state, { { to = PROVIDER, msg = { rss_add_feed = { url = url } } } }
		elseif msg == "rule-new" then
			state.editing = blank_rule()
		elseif msg == "rule-cancel" then
			state.editing = nil
		elseif rule and msg == "rule-regex" then
			rule.regex = not rule.regex
		elseif rule and msg == "rule-enabled" then
			rule.enabled = not rule.enabled
		elseif msg == "rule-category-menu" then
			state.category_open = not state.category_open
		elseif msg == "rule-category-close" then
			state.category_open = false
		elseif rule and msg == "rule-save" then
			state.editing = nil
			return state, { { to = PROVIDER, msg = { rss_rule = rule } } }
		end
		return state
	end,

	view = function(state, app)
		local torrent = app.torrent
		local rss = torrent and torrent.rss
		if not rss then
			return loading { block = true, text = "Reading qBittorrent's feeds…" }
		end
		if rss.error then
			return error_state { block = true, title = "Couldn't read the feeds", details = rss.error, retry = { page = "rss" }, to = PROVIDER }
		end
		local categories = (torrent.filters and torrent.filters.categories) or {}
		return ui.row {
			grow = true,
			gap = "none",
			feeds_column(state, rss),
			ui.divider(),
			articles_column(state, rss),
			ui.divider(),
			rules_column(state, rss, categories),
		}
	end,
}
