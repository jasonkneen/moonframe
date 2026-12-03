-- A title's page: its backdrop, name, year and length, what it is about,
-- Play (or Resume, and Start Over), and for a show its seasons and
-- episodes.

type Props = {
	detail: any,
	width: number?,
}

local pager_row = use "pager-row"

local function length(seconds: number?): string?
	if not seconds or seconds <= 0 then
		return nil
	end
	local minutes = math.floor(seconds / 60 + 0.5)
	if minutes >= 60 then
		return `{minutes // 60} h {minutes % 60} min`
	end
	return `{minutes} min`
end

local function left(item: any): string?
	if not item.duration or (item.progress or 0) <= 0 then
		return nil
	end
	return `{length(item.duration - (item.position or 0)) or "1 min"} left`
end

local function episode_row(item: any)
	return ui.row {
		class = "title-detail-episode",
		align = "center",
		msg = if item.play then { play = item.play } else nil,
		if item.thumb
			then ui.image { src = item.thumb, width = 160, height = 90, fit = "cover", class = "title-detail-still" }
			else ui.column { class = "title-detail-still", width = 160, height = 90 },
		ui.column {
			grow = true,
			gap = "none",
			ui.text { `{item.episode or ""}. {item.name or ""}`, weight = "medium", truncate = true },
			ui.text { item.overview or "", class = "title-detail-faint", lines = 2 },
			ui.text { left(item) or length(item.duration) or "", class = "title-detail-faint" },
		},
		item.played and ui.icon { name = "check", size = "small" },
	}
end

return component {
	title = "Title Detail",
	category = "Content",
	icon = "image",
	description = "A film's or show's page: backdrop, facts, overview, Play or Resume, seasons and episodes.",
	when = "Opening a title in Matinee. For a row of titles use `media-row`.",
	props = {
		detail = "{ item, seasons = { {id, name} }, episodes = { item }, season } from the library; an item's `play` is what Play sends as `{ play = ... }`",
		width = "the page's width, for the backdrop",
	},
	styles = {
		[".title-detail"] = { gap = 14 },
		[".title-detail-backdrop"] = { radius = 12, clip = true, background = "muted" },
		[".title-detail-name"] = { size = "headline", weight = "bold" },
		[".title-detail-faint"] = { size = "small", color = "muted-foreground" },
		[".title-detail-overview"] = { color = "foreground" },
		[".title-detail-episode"] = { gap = 12, padding = 6, radius = 10 },
		[".title-detail-episode:hover"] = { background = "list-hover" },
		[".title-detail-still"] = { radius = 6, background = "muted", clip = true },
	},
	example = {
		detail = {
			item = { title = "Bars and Tones", kind = "Series", year = 2026, overview = "Colour bars, and the tones that go with them." },
			seasons = { { id = "s1", name = "Season 1" } },
			season = "s1",
			episodes = { { name = "Pilot", episode = 1, duration = 150, played = true } },
		},
	},
	build = function(props: Props)
		local detail: any = props.detail or {}
		local item: any = detail.item or {}
		local width = math.max((props.width or 900) - 48, 300)
		local facts: { string } = {}
		for _, fact in { if item.kind == "Episode" then item.subtitle else nil, item.year and tostring(item.year), length(item.duration) } do
			if fact then
				table.insert(facts, fact)
			end
		end
		-- A show plays its next episode.
		local playing: any = if item.play then item else detail.next
		local resuming = playing and (playing.progress or 0) > 0 and playing.play
		local seasons: { Element } = {}
		for _, season in detail.seasons or {} do
			table.insert(seasons, ui.button {
				season.name or "Season",
				msg = { season = season.id, series = item.id },
				variant = if season.id == detail.season then "primary" else "ghost",
			})
		end
		local episodes: { Element } = {}
		for _, episode in detail.episodes or {} do
			table.insert(episodes, episode_row(episode))
		end
		return ui.column {
			class = "title-detail",
			(item.backdrop or item.thumb) and ui.image {
				src = item.backdrop or item.thumb,
				width = width,
				height = math.floor(width * 9 / 32),
				fit = "cover",
				class = "title-detail-backdrop",
			},
			ui.text { item.title or "", class = "title-detail-name" },
			#facts > 0 and ui.text { table.concat(facts, " · "), class = "title-detail-faint" },
			playing and playing.play and ui.row {
				gap = "small",
				ui.button {
					if resuming then `Resume{if playing ~= item then " " .. (playing.subtitle or "") else ""} · {left(playing) or ""}`
						elseif playing ~= item then `Play {playing.subtitle or ""}`
						else "Play",
					icon = "play",
					variant = "primary",
					msg = { play = playing.play },
				},
				resuming and ui.button { "Start Over", msg = { play = playing.play, over = true } },
			},
			detail.loading and ui.text { "Loading…", class = "title-detail-faint" },
			item.overview and ui.text { item.overview, class = "title-detail-overview", wrap = true },
			#seasons > 0 and ui.row { gap = "small", scroll = "x", table.unpack(seasons) },
			#episodes > 0 and ui.column { gap = "none", table.unpack(episodes) },
			(detail.episode_pages or 1) > 1 and pager_row {
				label = "Episodes, page",
				page = (detail.episode_page or 0) + 1,
				pages = detail.episode_pages,
				previous = { episodes_page = (detail.episode_page or 0) - 1, series = item.id, season = detail.season },
				next = { episodes_page = (detail.episode_page or 0) + 1, series = item.id, season = detail.season },
			},
		}
	end,
}
