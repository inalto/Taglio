# status: source
# Reference catalog: every other language is compared with this file.
# Format: `key = text`, see the documentation of the module `i18n`. Key prefixes name the place of
# use: menu-, action- (commands and buttons), panel-, tool-, common-, process-, job-, status-,
# dialog-, prefs-, library-, safety-. Add new keys to the matching section, here and in it.ftl.

## Menus
menu-file = File
menu-edit = Edit
menu-view = View
menu-draw = Draw
menu-arrange = Arrange
menu-tools = Tools
menu-laser = Laser
menu-window = Window
menu-language = Language
menu-help = Help
menu-recent-files = Recent files
menu-panels = Panels
menu-layouts = Window layouts

## Actions: files and general
action-new = New
action-open = Open
action-save = Save
action-save-as = Save as
action-import = Import
action-export = Export
action-close = Close
action-quit = Quit
action-ok = OK
action-cancel = Cancel
action-apply = Apply
action-yes = Yes
action-no = No
action-add = Add
action-remove = Remove
action-edit = Edit
action-rename = Rename
action-search = Search
action-reset = Reset
action-refresh = Refresh
action-browse = Browse
action-retry = Try again
action-continue = Continue
action-dont-save = Don't save
action-restore = Restore
action-restore-defaults = Restore defaults
action-show-details = Show details

## Actions: editing
action-undo = Undo
action-redo = Redo
action-cut = Cut
action-copy = Copy
action-paste = Paste
action-paste-in-place = Paste in place
action-duplicate = Duplicate
action-delete = Delete
action-select-all = Select all
action-invert-selection = Invert selection
action-select-open-paths = Select open paths
action-group = Group
action-ungroup = Ungroup
action-lock = Lock
action-unlock = Unlock
action-convert-to-path = Convert to path
action-edit-nodes = Edit nodes
action-close-path = Close path
action-join-paths = Join paths
action-simplify = Simplify
action-remove-duplicates = Remove duplicate lines

## Actions: arranging
action-align-left = Align left
action-align-center = Align centers horizontally
action-align-right = Align right
action-align-top = Align top
action-align-middle = Align centers vertically
action-align-bottom = Align bottom
action-distribute-horizontal = Distribute horizontally
action-distribute-vertical = Distribute vertically
action-flip-horizontal = Flip horizontally
action-flip-vertical = Flip vertically
action-rotate-left = Rotate 90° left
action-rotate-right = Rotate 90° right
action-bring-to-front = Bring to front
action-send-to-back = Send to back
action-center-on-workspace = Center on workspace
action-nest = Nest parts
action-weld = Weld
action-boolean-union = Union
action-boolean-subtract = Subtract
action-boolean-intersect = Intersect
action-offset = Offset shapes
action-array = Create array

## Actions: view
action-zoom-in = Zoom in
action-zoom-out = Zoom out
action-zoom-to-fit = Zoom to fit
action-zoom-to-selection = Zoom to selection
action-toggle-grid = Show grid
action-toggle-snap = Snap to grid
action-full-screen = Full screen

## Actions: machine and job
action-connect = Connect
action-disconnect = Disconnect
action-preview = Preview
action-start = Start
action-pause = Pause
action-resume = Resume
action-stop = Stop
action-home = Home the machine
action-jog = Jog
action-frame = Trace the job area
action-frame-outline = Trace the outline
action-set-origin = Set origin here
action-clear-origin = Clear origin
action-go-to-origin = Go to origin
action-focus = Focus
action-test-fire = Test fire
action-save-job-file = Save machine file
action-clear-alarm = Clear alarm

## Panels
panel-operations = Operations
panel-properties = Properties
panel-laser-control = Laser control
panel-jog = Jog and position
panel-console = Console
panel-materials = Material library
panel-art = Art library
panel-preview = Job preview
panel-camera = Camera
panel-notes = Notes and checklist
panel-variables = Variable text
panel-colors = Colors
panel-history = History
panel-messages = Messages

## Drawing tools
tool-select = Select
tool-line = Line
tool-rectangle = Rectangle
tool-ellipse = Ellipse
tool-polygon = Polygon
tool-text = Text
tool-barcode = Barcode
tool-measure = Measure
tool-tabs = Place tabs
tool-trim = Trim

## Common words
common-name = Name
common-description = Description
common-settings = Settings
common-language = Language
common-units = Units
common-file = File
common-project = Project
common-untitled = Untitled
common-device = Device
common-material = Material
common-thickness = Thickness
common-preset = Preset
common-image = Image
common-text = Text
common-font = Font
common-color = Color
common-width = Width
common-height = Height
common-position = Position
common-rotation = Rotation
common-size = Size
common-distance = Distance
common-time = Time
common-tags = Tags
common-shortcut = Shortcut
common-error = Error
common-warning = Warning
common-information = Information
common-loading = Loading
common-none = None
common-all = All
common-on = On
common-off = Off
common-unlinked = Not linked

## Process settings
process-mode = Mode
process-line = Line
process-fill = Fill
process-offset-fill = Offset fill
process-image = Image
process-fill-and-line = Fill and line
process-speed = Speed
process-power = Power
process-min-power = Minimum power
process-max-power = Maximum power
process-passes = Passes
process-interval = Line interval
process-angle = Scan angle
process-cross-hatch = Cross-hatch
process-overscan = Overscan
process-bidirectional = Bidirectional
process-kerf = Kerf offset
process-overcut = Overcut
process-lead-in = Lead-in
process-lead-out = Lead-out
process-tabs = Tabs
process-pierce = Pierce time
process-air-assist = Air assist
process-z-offset = Z offset
process-z-step = Z step per pass
process-frequency = Frequency
process-output = Output
process-show = Show
process-dithering = Dithering
process-brightness = Brightness
process-contrast = Contrast
process-invert = Invert

## Job
job-start-from = Start from
job-start-absolute = Absolute coordinates
job-start-current = Current position
job-start-user-origin = User origin
job-selection-only = Selected shapes only
job-estimated-time = Estimated time
job-progress = { $percent } % done
job-remaining = { $time } left
job-finished = Job finished in { $time }.
job-stopped = The job was stopped.
job-pass-count = { $count ->
    [one] { $count } pass
   *[other] { $count } passes
}

## Machine status
status-disconnected = Disconnected
status-connecting = Connecting
status-idle = Ready
status-running = Running
status-paused = Paused
status-homing = Homing
status-alarm = Alarm
status-door-open = Door open
status-simulator = SIMULATOR

## Selection and lists
selection-count = { $count ->
    [0] Nothing selected
    [one] { $count } shape selected
   *[other] { $count } shapes selected
}
conflicts-count = { $count ->
    [one] { $count } conflict
   *[other] { $count } conflicts
}

## Dialogs
dialog-unsaved-title = Save changes?
dialog-unsaved-text = "{ $name }" has unsaved changes.
dialog-overwrite-text = "{ $name }" already exists. Replace it?
dialog-delete-text = Delete "{ $name }"? This cannot be undone.
dialog-recovery-title = Recover your work
dialog-recovery-text = Taglio closed unexpectedly. An autosaved version from { $time } is available.
dialog-missing-file = The file "{ $path }" cannot be found.
dialog-open-failed = Cannot open "{ $name }": { $reason }
dialog-save-failed = Cannot save "{ $name }": { $reason }
dialog-add-device = Add device
dialog-preferences = Preferences
dialog-hotkeys = Keyboard shortcuts
dialog-hotkey-taken = { $keys } is already used by "{ $command }".
dialog-about = About Taglio

## Preferences
prefs-theme = Theme
prefs-theme-system = Same as system
prefs-theme-light = Light
prefs-theme-dark = Dark
prefs-theme-high-contrast = High contrast
prefs-ui-scale = Interface size
prefs-beginner-mode = Beginner mode
prefs-autosave = Autosave
prefs-curve-quality = Curve quality
prefs-check-updates = Check for updates
prefs-backups = Backups

## Libraries, bundles and support
library-update-from = Update from library
library-update-to = Update library from operation
library-link = Link to preset
library-unlink = Unlink
library-out-of-date = The preset has changed in the library.
library-keep-mine = Keep mine
library-take-theirs = Take theirs
library-keep-both = Keep both
bundle-export = Export bundle
bundle-import = Import bundle
support-create = Create support archive
support-review = Check every entry before saving. Automatic redaction can miss private details.

## Safety
safety-title = Safety
safety-never-unattended = Never leave a running laser unattended.
safety-eye-protection = Wear protective glasses rated for the wavelength of your laser.
safety-extraction = Switch on the fume extraction.
safety-fire = Keep a fire extinguisher within reach.
safety-material = Never process PVC or unknown materials: they can release toxic gas.
safety-software-stop = The Stop button is not an emergency stop. Use the switch on the machine in an emergency.
safety-out-of-bounds = The job leaves the working area of the machine.
safety-confirm-start = Is the machine ready and the area clear?
safety-checklist-open = { $count ->
    [one] { $count } required check is still open.
   *[other] { $count } required checks are still open.
}
safety-beam-on = The beam will switch on.
safety-machine-moves = The machine will move.
safety-no-position = The machine position is unknown. Home the machine first.
