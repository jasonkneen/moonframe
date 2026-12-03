-- Sound and subtitle tracks, in a panel beside the picture: a popover menu
-- would open under `ui.video`'s native view, which lies above the window's
-- drawing, so the picture makes room instead.

type Track = {
	index: number,
	codec: string?,
	language: string?,
	title: string?,
	channels: number?,
	default: boolean?,
	forced: boolean?,
	drawable: boolean?,
}

type Props = {
	tracks: any,
	chosen: any,
	close: any,
}

local LANGUAGES: { [string]: string } = {
	ara = "Arabic", chi = "Chinese", zho = "Chinese", dan = "Danish", dut = "Dutch", nld = "Dutch",
	eng = "English", fin = "Finnish", fre = "French", fra = "French", ger = "German", deu = "German",
	gre = "Greek", ell = "Greek", heb = "Hebrew", hin = "Hindi", ita = "Italian", jpn = "Japanese",
	kor = "Korean", nor = "Norwegian", pol = "Polish", por = "Portuguese", rus = "Russian",
	spa = "Spanish", swe = "Swedish", tur = "Turkish", ukr = "Ukrainian",
}

local CODECS: { [string]: string } = {
	subrip = "SRT", srt = "SRT", ass = "ASS", ssa = "SSA", webvtt = "WebVTT", mov_text = "Text",
	hdmv_pgs_subtitle = "PGS", dvd_subtitle = "VobSub", dvb_subtitle = "DVB",
	aac = "AAC", ac3 = "Dolby Digital", eac3 = "Dolby Digital Plus", truehd = "Dolby TrueHD",
	dts = "DTS", flac = "FLAC", opus = "Opus", mp3 = "MP3", pcm_s16le = "PCM", pcm_s24le = "PCM",
}

local CHANNELS: { [number]: string } = { [1] = "Mono", [2] = "Stereo", [6] = "5.1", [8] = "7.1" }

local function label(track: Track, number: number): string
	local language = track.language and (LANGUAGES[track.language] or track.language)
	local name = track.title or language or `Track {number}`
	if track.title and language and not string.find(track.title, language, 1, true) then
		name = `{name} ({language})`
	end
	return name
end

local function detail(track: Track, sound: boolean): string
	local codec = track.codec or ""
	local parts = { CODECS[codec] or string.upper(codec) }
	if sound and track.channels then
		table.insert(parts, CHANNELS[track.channels] or `{track.channels} ch`)
	end
	if track.forced then
		table.insert(parts, "Forced")
	end
	if not sound and track.drawable == false then
		table.insert(parts, "not drawn yet")
	end
	return table.concat(parts, " · ")
end

local function row(text: string, sub: string?, chosen: boolean, msg: any, disabled: boolean?)
	return ui.row {
		class = if chosen then "track-panel-row track-panel-chosen" else "track-panel-row",
		align = "center",
		msg = if disabled then nil else msg,
		ui.column {
			grow = true,
			gap = "none",
			ui.text { text, tone = if disabled then "muted" else nil, truncate = true },
			sub and sub ~= "" and ui.text { sub, class = "track-panel-detail" },
		},
		chosen and ui.icon { name = "check", size = "small" },
	}
end

return component {
	title = "Track Panel",
	category = "Content",
	icon = "list",
	description = "A player's sound and subtitle tracks, the chosen ones checked.",
	when = "Choosing a film's audio language or subtitles beside the picture in Matinee. For a menu over other content use `dropdown`.",
	props = {
		tracks = "{ audio = { Track }, subtitles = { Track } } as the engine lists them: index, codec, language, title, channels, default, forced, drawable",
		chosen = "{ audio = index?, subtitles = index? }",
		close = "message the close button sends",
	},
	styles = {
		[".track-panel"] = { width = 300, padding = 12, gap = 6, background = "card", border = "left", border_color = "border" },
		[".track-panel-heading"] = { size = "small", weight = "semibold", color = "muted-foreground", padding = { 8, 8, 2, 8 } },
		[".track-panel-row"] = { padding = { 6, 8 }, gap = 8, radius = 8 },
		[".track-panel-row:hover"] = { background = "list-hover" },
		[".track-panel-chosen"] = { background = "list-active" },
		[".track-panel-detail"] = { size = "small", color = "muted-foreground" },
	},
	example = {
		tracks = {
			audio = {
				{ index = 1, codec = "eac3", language = "eng", channels = 6, default = true },
				{ index = 2, codec = "aac", language = "fre", title = "Français", channels = 2 },
			},
			subtitles = {
				{ index = 3, codec = "subrip", language = "eng", drawable = true },
				{ index = 4, codec = "hdmv_pgs_subtitle", language = "fre", drawable = false },
			},
		},
		chosen = { audio = 1, subtitles = 3 },
	},
	build = function(props: Props)
		local tracks: any = props.tracks or {}
		local chosen: any = props.chosen or {}
		local rows: { any } = {
			ui.row {
				align = "center",
				ui.text { "Audio & Subtitles", weight = "semibold" },
				ui.spacer(),
				props.close and ui.button { "Done", msg = props.close, variant = "ghost" },
			},
			ui.text { "Audio", class = "track-panel-heading" },
		}
		for number, track: Track in tracks.audio or {} do
			table.insert(rows, row(label(track, number), detail(track, true), chosen.audio == track.index, { audio = track.index }))
		end
		if #(tracks.audio or {}) == 0 then
			table.insert(rows, ui.text { "No sound", class = "track-panel-detail" })
		end
		table.insert(rows, ui.text { "Subtitles", class = "track-panel-heading" })
		table.insert(rows, row("Off", nil, chosen.subtitles == nil, { subtitles = -1 }))
		for number, track: Track in tracks.subtitles or {} do
			table.insert(
				rows,
				row(label(track, number), detail(track, false), chosen.subtitles == track.index, { subtitles = track.index }, track.drawable == false)
			)
		end
		return ui.column { class = "track-panel", scroll = true, gap = "small", table.unpack(rows) }
	end,
}
