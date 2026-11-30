-- feature: messaging
-- A QR code for a text (a link, an invite), encoded here in Luau: byte
-- mode, the smallest version (1 to 15) that holds it at the error
-- correction level asked for, and the mask with the lowest penalty. Dark
-- modules on white with the four-module quiet zone, in any theme, so a
-- phone's camera reads it.

type Props = {
	text: string,
	level: string?,
	size: number?,
	mask: number?,
	tooltip: string?,
}

-- Error correction codewords per block and number of blocks, by level and
-- version (ISO/IEC 18004 table 9).
local ECC_PER_BLOCK: { [string]: { number } } = {
	L = { 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30 },
	M = { 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28 },
	Q = { 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30, 30, 30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30 },
	H = { 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30 },
}
local BLOCKS: { [string]: { number } } = {
	L = { 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25 },
	M = { 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49 },
	Q = { 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29, 34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68 },
	H = { 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81 },
}
-- The two format bits that name each level.
local FORMAT_LEVEL: { [string]: number } = { L = 1, M = 0, Q = 3, H = 2 }

-- The largest version drawn: a run of modules is an element, and a view
-- holds at most 10,000 of them; version 15 (77 modules a side) stays
-- well under, and holds 412 bytes at level M.
local MAX_VERSION = 15

local band, bor, bxor, lshift, rshift = bit32.band, bit32.bor, bit32.bxor, bit32.lshift, bit32.rshift

local function bit(value: number, index: number): boolean
	return band(rshift(value, index), 1) ~= 0
end

-- Modules left for data and error correction in a version.
local function raw_modules(version: number): number
	local result = (16 * version + 128) * version + 64
	if version >= 2 then
		local count = version // 7 + 2
		result -= (25 * count - 10) * count - 55
		if version >= 7 then
			result -= 36
		end
	end
	return result
end

local function data_codewords(version: number, level: string): number
	return raw_modules(version) // 8 - ECC_PER_BLOCK[level][version] * BLOCKS[level][version]
end

-- Multiplication in GF(2^8) modulo x^8 + x^4 + x^3 + x^2 + 1.
local function gf_multiply(x: number, y: number): number
	local z = 0
	for index = 7, 0, -1 do
		z = bxor(band(lshift(z, 1), 0xFF), if bit(z, 7) then 0x1D else 0)
		if bit(y, index) then
			z = bxor(z, x)
		end
	end
	return z
end

-- The Reed-Solomon generator of `degree`, highest power first, leading 1 left out.
local function rs_divisor(degree: number): { number }
	local result = table.create(degree, 0)
	result[degree] = 1
	local root = 1
	for _ = 1, degree do
		for index = 1, degree do
			result[index] = gf_multiply(result[index], root)
			if index < degree then
				result[index] = bxor(result[index], result[index + 1])
			end
		end
		root = gf_multiply(root, 2)
	end
	return result
end

local function rs_remainder(data: { number }, divisor: { number }): { number }
	local result = table.create(#divisor, 0)
	for _, byte in data do
		local factor = bxor(byte, table.remove(result, 1) :: number)
		table.insert(result, 0)
		for index, coefficient in divisor do
			result[index] = bxor(result[index], gf_multiply(coefficient, factor))
		end
	end
	return result
end

-- The text's bytes in byte mode, padded to the version's data codewords.
local function codewords(text: string, version: number, level: string): { number }
	local bits: { boolean } = {}
	local function push(value: number, count: number)
		for index = count - 1, 0, -1 do
			table.insert(bits, bit(value, index))
		end
	end
	push(4, 4)
	push(#text, if version <= 9 then 8 else 16)
	for index = 1, #text do
		push(string.byte(text, index), 8)
	end
	local capacity = data_codewords(version, level) * 8
	push(0, math.min(4, capacity - #bits))
	push(0, (8 - #bits % 8) % 8)
	local bytes: { number } = {}
	for start = 1, #bits, 8 do
		local byte = 0
		for offset = 0, 7 do
			byte = byte * 2 + (if bits[start + offset] then 1 else 0)
		end
		table.insert(bytes, byte)
	end
	local pad = 0xEC
	while #bytes < capacity // 8 do
		table.insert(bytes, pad)
		pad = if pad == 0xEC then 0x11 else 0xEC
	end
	return bytes
end

-- The data split into blocks, each with its error correction, interleaved.
local function interleave(data: { number }, version: number, level: string): { number }
	local count = BLOCKS[level][version]
	local ecc_length = ECC_PER_BLOCK[level][version]
	local raw = raw_modules(version) // 8
	local short_count = count - raw % count
	local short_length = raw // count
	local divisor = rs_divisor(ecc_length)
	local blocks: { { number } } = {}
	local at = 1
	for index = 1, count do
		local length = short_length - ecc_length + (if index <= short_count then 0 else 1)
		local block = table.move(data, at, at + length - 1, 1, {})
		at += length
		local ecc = rs_remainder(block, divisor)
		if index <= short_count then
			table.insert(block, 0)
		end
		table.move(ecc, 1, #ecc, #block + 1, block)
		table.insert(blocks, block)
	end
	local result: { number } = {}
	for column = 1, #blocks[1] do
		for index, block in blocks do
			if column ~= short_length - ecc_length + 1 or index > short_count then
				table.insert(result, block[column])
			end
		end
	end
	return result
end

local function alignment_positions(version: number): { number }
	if version == 1 then
		return {}
	end
	local count = version // 7 + 2
	local size = version * 4 + 17
	local step = (version * 8 + count * 3 + 5) // (count * 4 - 4) * 2
	local result = { 6 }
	for index = 1, count - 1 do
		table.insert(result, 2, size - 7 - (index - 1) * step)
	end
	return result
end

local MASKS: { (x: number, y: number) -> boolean } = {
	function(x, y) return (x + y) % 2 == 0 end,
	function(_, y) return y % 2 == 0 end,
	function(x, _) return x % 3 == 0 end,
	function(x, y) return (x + y) % 3 == 0 end,
	function(x, y) return (x // 3 + y // 2) % 2 == 0 end,
	function(x, y) return x * y % 2 + x * y % 3 == 0 end,
	function(x, y) return (x * y % 2 + x * y % 3) % 2 == 0 end,
	function(x, y) return ((x + y) % 2 + x * y % 3) % 2 == 0 end,
}

type Grid = { { boolean } }

-- The modules of a version before data: finder, timing and alignment
-- patterns and version bits, and which of them are function modules.
local function function_patterns(version: number): (Grid, Grid)
	local size = version * 4 + 17
	local modules, fixed = {}, {}
	for y = 0, size - 1 do
		local row, reserved = {}, {}
		for x = 0, size - 1 do
			row[x], reserved[x] = false, false
		end
		modules[y], fixed[y] = row, reserved
	end
	local function set(x: number, y: number, dark: boolean)
		modules[y][x] = dark
		fixed[y][x] = true
	end
	for index = 0, size - 1 do
		set(6, index, index % 2 == 0)
		set(index, 6, index % 2 == 0)
	end
	for _, centre in { { 3, 3 }, { size - 4, 3 }, { 3, size - 4 } } do
		for dy = -4, 4 do
			for dx = -4, 4 do
				local x, y = centre[1] + dx, centre[2] + dy
				if x >= 0 and x < size and y >= 0 and y < size then
					local distance = math.max(math.abs(dx), math.abs(dy))
					set(x, y, distance ~= 2 and distance ~= 4)
				end
			end
		end
	end
	local positions = alignment_positions(version)
	local last = #positions
	for i, x in positions do
		for j, y in positions do
			local corner = (i == 1 and j == 1) or (i == 1 and j == last) or (i == last and j == 1)
			if not corner then
				for dy = -2, 2 do
					for dx = -2, 2 do
						set(x + dx, y + dy, math.max(math.abs(dx), math.abs(dy)) ~= 1)
					end
				end
			end
		end
	end
	-- Reserve the format areas; `draw_format` fills them per mask.
	for index = 0, 8 do
		fixed[8][index], fixed[index][8] = true, true
	end
	for index = 0, 7 do
		fixed[8][size - 1 - index], fixed[size - 1 - index][8] = true, true
	end
	if version >= 7 then
		local remainder = version
		for _ = 1, 12 do
			remainder = bxor(lshift(remainder, 1), rshift(remainder, 11) * 0x1F25)
		end
		local bits = bor(lshift(version, 12), remainder)
		for index = 0, 17 do
			local a, b = size - 11 + index % 3, index // 3
			set(a, b, bit(bits, index))
			set(b, a, bit(bits, index))
		end
	end
	return modules, fixed
end

local function draw_format(modules: Grid, size: number, level: string, mask: number)
	local data = bor(lshift(FORMAT_LEVEL[level], 3), mask)
	local remainder = data
	for _ = 1, 10 do
		remainder = bxor(lshift(remainder, 1), rshift(remainder, 9) * 0x537)
	end
	local bits = bxor(bor(lshift(data, 10), remainder), 0x5412)
	for index = 0, 5 do
		modules[index][8] = bit(bits, index)
	end
	modules[7][8] = bit(bits, 6)
	modules[8][8] = bit(bits, 7)
	modules[8][7] = bit(bits, 8)
	for index = 9, 14 do
		modules[8][14 - index] = bit(bits, index)
	end
	for index = 0, 7 do
		modules[8][size - 1 - index] = bit(bits, index)
	end
	for index = 8, 14 do
		modules[size - 15 + index][8] = bit(bits, index)
	end
	modules[size - 8][8] = true
end

local function place_data(modules: Grid, fixed: Grid, size: number, data: { number })
	local at = 0
	local right = size - 1
	while right >= 1 do
		if right == 6 then
			right = 5
		end
		local upward = band(right + 1, 2) == 0
		for vertical = 0, size - 1 do
			for offset = 0, 1 do
				local x = right - offset
				local y = if upward then size - 1 - vertical else vertical
				if not fixed[y][x] and at < #data * 8 then
					modules[y][x] = bit(data[at // 8 + 1], 7 - at % 8)
					at += 1
				end
			end
		end
		right -= 2
	end
end

local FINDER = { true, false, true, true, true, false, true }

-- The penalty of a masked symbol: long runs, 2x2 blocks, finder-like
-- patterns, and an unbalanced share of dark modules.
local function penalty(modules: Grid, size: number): number
	local score = 0
	for horizontal = 0, 1 do
		local function at(i: number, j: number): boolean
			return if horizontal == 1 then modules[i][j] else modules[j][i]
		end
		for i = 0, size - 1 do
			local run = 1
			for j = 1, size do
				if j < size and at(i, j) == at(i, j - 1) then
					run += 1
				else
					if run >= 5 then
						score += run - 2
					end
					run = 1
				end
			end
			for j = 0, size - 7 do
				local matches = true
				for k = 1, 7 do
					if at(i, j + k - 1) ~= FINDER[k] then
						matches = false
						break
					end
				end
				if matches then
					local function dark_in(from: number, to: number): boolean
						for k = from, to do
							if k >= 0 and k < size and at(i, k) then
								return true
							end
						end
						return false
					end
					if not dark_in(j - 4, j - 1) or not dark_in(j + 7, j + 10) then
						score += 40
					end
				end
			end
		end
	end
	local dark = 0
	for y = 0, size - 1 do
		for x = 0, size - 1 do
			local here = modules[y][x]
			if here then
				dark += 1
			end
			if x < size - 1 and y < size - 1 and here == modules[y][x + 1] and here == modules[y + 1][x] and here == modules[y + 1][x + 1] then
				score += 3
			end
		end
	end
	return score + math.abs(dark * 200 // (size * size) - 100)
end

local function masked(modules: Grid, fixed: Grid, size: number, level: string, mask: number): Grid
	local result: Grid = {}
	local invert = MASKS[mask + 1]
	for y = 0, size - 1 do
		local row = {}
		for x = 0, size - 1 do
			row[x] = if fixed[y][x] then modules[y][x] else modules[y][x] ~= invert(x, y)
		end
		result[y] = row
	end
	draw_format(result, size, level, mask)
	return result
end

-- The modules of `text`, rows of booleans from 0, or nil when it does not fit.
local function encode(text: string, level: string, mask: number?): (Grid?, number)
	local version = 1
	local count_bits = 8
	while version <= MAX_VERSION do
		count_bits = if version <= 9 then 8 else 16
		if 4 + count_bits + #text * 8 <= data_codewords(version, level) * 8 then
			break
		end
		version += 1
	end
	if version > MAX_VERSION then
		return nil, 0
	end
	local size = version * 4 + 17
	local modules, fixed = function_patterns(version)
	place_data(modules, fixed, size, interleave(codewords(text, version, level), version, level))
	if mask then
		return masked(modules, fixed, size, level, mask), size
	end
	local best, best_score = nil, math.huge
	for each = 0, 7 do
		local candidate = masked(modules, fixed, size, level, each)
		local score = penalty(candidate, size)
		if score < best_score then
			best, best_score = candidate, score
		end
	end
	return best, size
end

-- The rows of runs for a code, and the pixels of a module; nil when the
-- text does not fit.
type Drawn = { rows: { any }, cell: number }

local function draw(text: string, level: string, mask: number?, side: number): Drawn?
	local modules, size = encode(text, level, mask)
	if not modules then
		return nil
	end
	local cell = math.max(1, side // (size + 8))
	local rows: { any } = {}
	for y = 0, size - 1 do
		local row = modules[y]
		local runs: { any } = {}
		local start = 0
		for x = 1, size do
			if x == size or row[x] ~= row[start] then
				table.insert(runs, ui.row {
					width = (x - start) * cell,
					height = cell,
					shrink = false,
					class = if row[start] then "qr-code-dark" else nil,
				})
				start = x
			end
		end
		table.insert(rows, ui.row { gap = "none", shrink = false, table.unpack(runs) })
	end
	return { rows = rows, cell = cell }
end

-- Codes drawn lately, by text, level, mask and size: a view that redraws
-- each second (an invite's countdown) encodes its code once. A few codes
-- show at a time, so the cache starts over once it holds 16.
local CACHE_SIZE = 16
local cache: { [string]: Drawn | false } = {}
local cached_count = 0

local function cached(key: string, make: () -> Drawn?): Drawn?
	local hit = cache[key]
	if hit ~= nil then
		return hit or nil
	end
	if cached_count >= CACHE_SIZE then
		table.clear(cache)
		cached_count = 0
	end
	local drawn = make()
	cache[key] = drawn or false
	cached_count += 1
	return drawn
end

return component {
	title = "QR Code",
	category = "Data",
	icon = "scan",
	description = "A QR code for a text or link, encoded in Luau: dark modules on white with a quiet zone, readable by a phone's camera in any theme.",
	when = "Pairing a phone, an invite link, a safety number or a payment address someone scans. Put the same text in a `copy-field` beside it for whoever cannot scan. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["text"] = "what the code holds (bytes: up to 520 at level L, 412 at M, 292 at Q, 220 at H)",
		["level"] = "error correction: L, M (default), Q or H",
		["size"] = "side in pixels, quiet zone included (default 160); modules round to whole pixels",
		["mask"] = "0 to 7: this mask instead of the one with the lowest penalty",
		["tooltip"] = "text under the pointer",
	},
	styles = {
		[".qr-code"] = { background = "#ffffff", radius = 8 },
		[".qr-code-dark"] = { background = "#000000" },
		[".qr-code-too-long"] = { color = "muted-foreground", size = "small" },
	},
	example = { text = "https://moonframe.dev", size = 140 },
	usage = [[local qr_code = use "qr-code"

qr_code { text = "https://moonframe.dev/invite/7Q2K", size = 180 }]],

	build = function(props: Props)
		local level = if props.level and ECC_PER_BLOCK[props.level] then props.level else "M"
		local mask = if props.mask and props.mask >= 0 and props.mask <= 7 then props.mask // 1 else nil
		local text = props.text or ""
		local key = `{level}{mask or "-"}{props.size or 160}\0{text}`
		local drawn = cached(key, function()
			return draw(text, level, mask, props.size or 160)
		end)
		if not drawn then
			return ui.text { "Too long for a QR code", class = "qr-code-too-long" }
		end
		local rows, cell = drawn.rows, drawn.cell
		return ui.column {
			class = "qr-code",
			gap = "none",
			hug = true,
			shrink = false,
			style = { padding = cell * 4 },
			tooltip = props.tooltip,
			table.unpack(rows),
		}
	end,
}
