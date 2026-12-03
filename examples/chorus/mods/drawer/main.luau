-- Right slide-in context drawer: switches cleanly between Thread Panel
-- (replies + Also send to #channel + composer), Member List (grouped by role
-- with live filter + Invite), and Channel Details (About / Pinned / Files / Members).

local channel_details = use "channel-details"
local chat_composer = use "chat-composer"
local member_list = use "member-list"
local message_row = use "message-row"
local thread_panel = use "thread-panel"

type State = {
	thread_draft: string,
	member_query: string,
	collapsed_groups: { [string]: boolean },
	details_tab: string,
	editing_topic: boolean,
	topic_channel: string?,
	topic_draft: string,
	editing_desc: boolean,
	desc_channel: string?,
	desc_draft: string,
	notif_open: boolean,
	file_query: string,
	file_type: string,
	details_member_query: string,
}

-- Element ids allow 1..64 of letters, digits, `-` and `_`; `channel-details`
-- appends suffixes up to `-member-search` (14 chars), so cap the prefix at 50.
local function details_id(raw: string): string
	local safe = string.gsub(raw, "[^%w%-]", function(c: string): string
		return string.format("_%02x", string.byte(c))
	end)
	local full = `chorus-details-{safe}`
	if #full <= 50 then
		return full
	end
	local hash = 5381
	for i = 1, #raw do
		hash = (hash * 33 + string.byte(raw, i)) % 4294967296
	end
	local tag = string.format("-%08x", hash)
	return string.sub(full, 1, 50 - #tag) .. tag
end

local function send_provider(payload: any): { { to: string, msg: any } }
	return { { to = "provider:chorus", msg = payload } }
end

return mod<<State>> {
	init = function(previous)
		return previous
			or {
				thread_draft = "",
				member_query = "",
				collapsed_groups = {},
				details_tab = "about",
				editing_topic = false,
				topic_channel = nil,
				topic_draft = "",
				editing_desc = false,
				desc_channel = nil,
				desc_draft = "",
				notif_open = false,
				file_query = "",
				file_type = "all",
				details_member_query = "",
			}
	end,

	update = function(state, msg)
		-- A field's `change = "name"` arrives as { msg = "name", value = ..., caret = ... };
		-- the handlers below read it as { name = value }.
		if type(msg) == "table" and type(msg.msg) == "string" and msg.value ~= nil then
			if msg.msg == "select" then
				msg = { select = { value = msg.value, caret = msg.caret } }
			else
				msg = { [msg.msg] = msg.value, caret = msg.caret }
			end
		end
		if msg == "close-drawer" then
			return state, send_provider({ cmd = "set_drawer", drawer = nil })
		elseif msg == "send-thread-reply" then
			local text = state.thread_draft
			state.thread_draft = ""
			if string.match(text, "%S") then
				return state, send_provider({ cmd = "send_thread_reply", text = text })
			end
		elseif msg == "clear-member-query" then
			state.member_query = ""
		elseif msg == "cancel-topic" then
			state.editing_topic = false
			state.topic_channel = nil
		elseif msg == "save-topic" then
			local target_cid = state.topic_channel
			local draft = state.topic_draft
			state.editing_topic = false
			state.topic_channel = nil
			if target_cid then
				return state, send_provider({ cmd = "update_topic", channel_id = target_cid, topic = draft })
			end
		elseif msg == "cancel-desc" then
			state.editing_desc = false
			state.desc_channel = nil
		elseif msg == "save-desc" then
			local target_cid = state.desc_channel
			local draft = state.desc_draft
			state.editing_desc = false
			state.desc_channel = nil
			if target_cid then
				return state, send_provider({ cmd = "update_description", channel_id = target_cid, description = draft })
			end
		elseif msg == "toggle-notif" then
			state.notif_open = not state.notif_open
		elseif msg == "dismiss-notif" then
			state.notif_open = false
		elseif type(msg) == "table" then
			if msg.start_edit_topic and type(msg.start_edit_topic) == "table" then
				state.editing_topic = true
				state.topic_channel = tostring(msg.start_edit_topic.channel_id)
				state.topic_draft = tostring(msg.start_edit_topic.value or "")
			elseif msg.start_edit_desc and type(msg.start_edit_desc) == "table" then
				state.editing_desc = true
				state.desc_channel = tostring(msg.start_edit_desc.channel_id)
				state.desc_draft = tostring(msg.start_edit_desc.value or "")
			elseif msg.jump_pinned then
				return state, send_provider({ cmd = "jump_message", message_id = msg.jump_pinned })
			elseif msg.thread_draft ~= nil then
				state.thread_draft = tostring(msg.thread_draft)
			elseif msg.member_query ~= nil then
				state.member_query = tostring(msg.member_query)
			elseif msg.toggle_group then
				local gid = tostring(msg.toggle_group)
				state.collapsed_groups[gid] = not state.collapsed_groups[gid]
			elseif msg.select_member then
				return state, send_provider({ cmd = "open_profile", member_id = msg.select_member })
			elseif msg.details_tab then
				state.details_tab = tostring(msg.details_tab)
			elseif msg.topic_draft ~= nil then
				state.topic_draft = tostring(msg.topic_draft)
			elseif msg.desc_draft ~= nil then
				state.desc_draft = tostring(msg.desc_draft)
			elseif msg.set_notif then
				state.notif_open = false
				return state, send_provider({ cmd = "set_notifications", level = msg.set_notif })
			elseif msg.file_query ~= nil then
				state.file_query = tostring(msg.file_query)
			elseif msg.file_type then
				state.file_type = tostring(msg.file_type)
			elseif msg.details_member_query ~= nil then
				state.details_member_query = tostring(msg.details_member_query)
			elseif msg.unpin then
				return state, send_provider({ cmd = "toggle_pin", message_id = msg.unpin })
			elseif msg.open_url and type(msg.open_url) == "string" and msg.open_url ~= "" then
				return state, { { to = "app:open", msg = msg.open_url } }
			elseif msg.cmd then
				return state, send_provider(msg)
			end
		end
	end,

	view = function(state, app)
		local chorus = app.chorus
		if not chorus or not chorus.drawer then
			return ui.column { class = "ch-drawer", grow = true }
		end

		local drawer = chorus.drawer
		local ch = chorus.channel or { id = "product-launch", name = "product-launch" }

		if drawer == "thread" and chorus.thread then
			local th = chorus.thread
			local parent = th.parent
			local reply_rows: { Element } = {}
			for _, rep in th.replies or {} do
				local reacts: { any } = {}
				for _, r in rep.reactions or {} do
					table.insert(reacts, {
						emoji = r.emoji,
						count = r.count,
						mine = r.mine,
						msg = { cmd = "toggle_reaction", channel_id = ch.id, message_id = th.id, reply_id = rep.id, emoji = r.emoji },
					})
				end
				table.insert(
					reply_rows,
					message_row {
						id = rep.id,
						author = rep.author,
						avatar_color = rep.avatar_color,
						color = rep.color,
						badge = rep.badge,
						badge_tone = rep.badge_tone,
						author_msg = { cmd = "open_profile", member_id = rep.author_id },
						time = rep.time,
						body = rep.body,
						selected = chorus.focused_reply_id == rep.id,
						reactions = reacts,
						to = "provider:chorus",
					}
				)
			end

			local panel_props: { [any]: any } = {
				title = "Thread",
				channel = if ch.is_dm then ch.name else `#{ch.name}`,
				close = "close-drawer",
				parent = message_row {
					id = `thread-parent-{parent.id}`,
					author = parent.author,
					avatar_color = parent.avatar_color,
					color = parent.color,
					badge = parent.badge,
					badge_tone = parent.badge_tone,
					author_msg = { cmd = "open_profile", member_id = parent.author_id },
					time = parent.time,
					body = parent.body,
					to = "provider:chorus",
				},
				reply_count = #(th.replies or {}),
				also_send = th.also_send == true,
				also_send_msg = { cmd = "toggle_also_send" },
				also_send_label = if ch.is_dm then `Also send to {ch.name}` else `Also send to #{ch.name}`,
				composer = chat_composer {
					id = `chorus-thread-composer-{th.id}`,
					value = state.thread_draft,
					placeholder = "Reply in thread…",
					change = "thread_draft",
					submit = "send-thread-reply",
					send = "send-thread-reply",
					rows = 2,
					max_rows = 5,
				},
			}
			for i, row in reply_rows do
				panel_props[i] = row
			end

			return ui.column {
				class = "ch-drawer",
				grow = true,
				gap = "none",
				thread_panel(panel_props),
			}
		end

		if drawer == "members" then
			return ui.column {
				class = "ch-drawer",
				grow = true,
				gap = "none",
				member_list {
					title = "Members",
					groups = chorus.member_groups or {},
					collapsed = state.collapsed_groups,
					selected = chorus.profile_id,
					query = state.member_query,
					search = "member_query",
					search_cancel = "clear-member-query",
					search_id = "chorus-member-search",
					search_placeholder = "Filter members…",
					select_event = "select_member",
					toggle_event = "toggle_group",
					invite = { cmd = "open_picker", mode = "invite-channel" },
					invite_label = "Invite people",
					grow = true,
				},
			}
		end

		-- Default right drawer: channel-details (About / Pinned / Files / Members)
		local details_members: { any } = {}
		for _, m in chorus.members or {} do
			table.insert(details_members, {
				id = m.id,
				name = m.name,
				handle = m.handle,
				color = m.avatar_color,
				status = m.status,
				role = m.badge or m.title,
				role_tone = m.badge_tone,
			})
		end

		local details_files: { any } = {}
		for _, f in chorus.files or {} do
			table.insert(details_files, {
				id = f.id,
				name = f.name,
				src = if type(f.src) == "string" and f.src ~= "" and not string.match(f.src, "^https?://")
					then f.src
					else nil,
				detail = f.detail,
				kind = f.kind,
				author = f.author,
				time = f.time,
				msg = if f.url and f.url ~= "" then { open_url = f.url } else f.msg,
			})
		end

		return ui.column {
			class = "ch-drawer",
			grow = true,
			gap = "none",
			channel_details {
				id = details_id(ch.id),
				name = ch.name,
				kind = ch.kind,
				tab = state.details_tab,
				tab_event = "details_tab",
				close = "close-drawer",
				topic = ch.topic,
				description = ch.description,
				editing_topic = state.editing_topic and state.topic_channel == ch.id,
				topic_draft = state.topic_draft,
				edit_topic = { start_edit_topic = { channel_id = ch.id, value = ch.topic or "" } },
				topic_change = "topic_draft",
				topic_save = "save-topic",
				topic_cancel = "cancel-topic",
				editing_description = state.editing_desc and state.desc_channel == ch.id,
				description_draft = state.desc_draft,
				edit_description = { start_edit_desc = { channel_id = ch.id, value = ch.description or "" } },
				description_change = "desc_draft",
				description_save = "save-desc",
				description_cancel = "cancel-desc",
				creator = ch.creator,
				created = ch.created,
				starred = ch.starred,
				star = { cmd = "toggle_star", channel_id = ch.id },
				notifications = ch.notifications or "all",
				notifications_open = state.notif_open,
				notifications_toggle = "toggle-notif",
				notifications_dismiss = "dismiss-notif",
				notifications_event = "set_notif",
				leave = if not ch.is_dm then { cmd = "leave_channel", channel_id = ch.id } else nil,
				pinned = chorus.pinned or {},
				jump_pinned = "jump_pinned",
				unpin = "unpin",
				files = details_files,
				file_query = state.file_query,
				file_search = "file_query",
				file_type = state.file_type,
				file_type_event = "file_type",
				members = details_members,
				member_query = state.details_member_query,
				member_search = "details_member_query",
				add_people = { cmd = "open_picker", mode = "invite-channel" },
				select_member = "select_member",
				grow = true,
			},
		}
	end,
}
