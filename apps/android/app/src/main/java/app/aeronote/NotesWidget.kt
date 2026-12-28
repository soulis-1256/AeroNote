package app.aeronote

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.Context
import android.content.Intent
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.util.SizeF
import android.view.View
import android.widget.RemoteViews
import app.aeronote.ffi.FfiChecklistItem
import app.aeronote.ffi.FfiNoteFilter
import app.aeronote.ffi.FfiNoteScope
import app.aeronote.ffi.FfiNoteSummary
import app.aeronote.ui.theme.noteTileArgb

/** The launcher only receives active public notes, even while the vault is open. */
class NotesWidget : AppWidgetProvider() {
    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) = update(context)

    override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) =
        update(context)

    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            ROW -> {
                val id = intent.getStringExtra("note") ?: return
                if (intent.hasExtra("index")) update(context, intent)
                else context.startActivity(openIntent(context, id).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            else -> super.onReceive(context, intent)
        }
    }

    private fun update(context: Context, task: Intent? = null) {
        val pending = goAsync()
        (context.applicationContext as AeroNoteApplication).refreshWidgets(task)
            .invokeOnCompletion { pending.finish() }
    }

    companion object {
        private const val ROW = "app.aeronote.widget.ROW"

        @Suppress("DEPRECATION") // Bundle.getParcelableArrayList is also needed on API 31–32.
        suspend fun refresh(app: AeroNoteApplication, task: Intent? = null) {
            val manager = AppWidgetManager.getInstance(app)
            val ids = manager.getAppWidgetIds(android.content.ComponentName(app, NotesWidget::class.java))
            if (ids.isEmpty()) return
            val bridge = app.getOrOpenBridge()
            val filter = FfiNoteFilter(FfiNoteScope.PUBLIC_ONLY, false, null, null)
            fun recent() = bridge.listNotes(filter).filterNot { it.isPrivate || it.done }.take(12)
            var notes = recent()
            if (task != null) {
                val note = notes.find { it.pinned && it.id == task.getStringExtra("note") }
                val item = note?.taskPreviews?.getOrNull(task.getIntExtra("index", -1))
                // Ignore double taps and stale rows after a sync, edit, archive or deletion.
                if (note != null && item != null && matchesTask(task, note, item)) {
                    bridge.toggleChecklistItem(note.id, item.index)
                    notes = recent()
                    val settings = bridge.getSettings()
                    if (settings.autoSyncWifi && !app.syncPaused) {
                        app.aeronoteSyncLater(hasRemoteAddresses = settings.remoteAddresses.isNotEmpty())
                    }
                }
            }
            for (id in ids) {
                val options = manager.getAppWidgetOptions(id)
                val views = if (Build.VERSION.SDK_INT >= 31) {
                    val sizes = options.getParcelableArrayList<SizeF>(AppWidgetManager.OPTION_APPWIDGET_SIZES)
                    sizes?.takeIf { it.isNotEmpty() }?.distinct()?.take(16)?.associateWith { size ->
                        render(app, id, notes, size.width.toInt(), size.height.toInt())
                    }?.let { RemoteViews(it) }
                } else null
                manager.updateAppWidget(id, views ?: render(app, id, notes,
                    options.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, 250),
                    options.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_HEIGHT, 128)))
            }
        }

        private fun matchesTask(intent: Intent, note: FfiNoteSummary, task: FfiChecklistItem) =
            intent.getLongExtra("revision", -1) == note.updatedAtEpochMs &&
                intent.getStringExtra("label") == task.label.take(256) &&
                intent.getBooleanExtra("checked", !task.checked) == task.checked

        private fun openIntent(context: Context, action: String) =
            Intent().setClassName(context, context.packageName + ".WidgetAction")
                .setData(Uri.parse("aeronote://widget/$action")).putExtra("widget", action)

        private fun open(context: Context, action: String) = PendingIntent.getActivity(
            context, 0, openIntent(context, action),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        private fun render(app: Context, id: Int, notes: List<FfiNoteSummary>, width: Int, height: Int): RemoteViews {
            val layout = WidgetLayout(width, height)
            if (layout.stackedActions) {
                return RemoteViews(app.packageName, R.layout.widget_capture).apply {
                    setOnClickPendingIntent(R.id.add, open(app, "new"))
                    setOnClickPendingIntent(R.id.tasks, open(app, "check"))
                }
            }
            val views = RemoteViews(app.packageName, R.layout.notes_widget)
            views.show(R.id.heading, layout.showTitle)
            views.show(R.id.tasks, width >= 116)
            views.setOnClickPendingIntent(R.id.heading, open(app, "notes"))
            views.setOnClickPendingIntent(R.id.tasks, open(app, "check"))
            views.setOnClickPendingIntent(R.id.add, open(app, "new"))
            views.show(R.id.empty, layout.showFeed && notes.isEmpty())
            views.setOnClickPendingIntent(R.id.empty, open(app, "notes"))
            views.removeAllViews(R.id.legacy_feed)
            val scrolling = Build.VERSION.SDK_INT >= 31
            val showNotes = layout.showFeed && notes.isNotEmpty()
            views.show(R.id.feed, scrolling && showNotes)
            views.show(R.id.legacy_feed, !scrolling && showNotes)
            if (!showNotes) return views

            // All rows share one explicit template. A task tap stays on the home screen.
            val template = Intent(app, NotesWidget::class.java).setAction(ROW)
                .setData(Uri.parse("aeronote://feed/$id"))
            val focus = layout.checklist(notes)
            if (Build.VERSION.SDK_INT >= 31) {
                views.setPendingIntentTemplate(R.id.feed, PendingIntent.getBroadcast(
                    app, id, template, PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
                val items = RemoteViews.RemoteCollectionItems.Builder()
                notes.forEachIndexed { index, note ->
                    val row = card(app, note, layout.showPreview, note === focus, null)
                    items.addItem(index.toLong(), row)
                }
                views.setRemoteAdapter(R.id.feed, items.build())
            } else {
                var remaining = height - 68
                for (note in notes) {
                    val rowHeight = if (note === focus) 54 + 48 * note.taskPreviews.take(2).size
                        else if (layout.showPreview) 68 else 54
                    if (remaining < rowHeight && note !== notes.first()) break
                    views.addView(R.id.legacy_feed, card(app, note, layout.showPreview, note === focus, template))
                    remaining -= rowHeight
                }
            }
            return views
        }

        private fun card(
            context: Context, note: FfiNoteSummary, preview: Boolean, showTasks: Boolean, legacy: Intent?,
        ): RemoteViews {
            val title = note.title.ifBlank { note.preview.ifBlank { context.getString(R.string.widget_untitled) } }
            val detail = note.taskPreviews.firstOrNull { !it.checked }?.label ?: note.preview
            val meta = when {
                note.taskTotal > 0u -> context.getString(R.string.widget_progress, note.taskDone.toInt(), note.taskTotal.toInt())
                note.pinned -> context.getString(R.string.widget_pinned)
                else -> ""
            }
            val hueIndex = note.colorIndex.toInt()
            return RemoteViews(context.packageName, R.layout.widget_note).apply {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    setColorStateList(
                        R.id.card,
                        "setBackgroundTintList",
                        ColorStateList.valueOf(noteTileArgb(hueIndex, dark = false)),
                        ColorStateList.valueOf(noteTileArgb(hueIndex, dark = true)),
                    )
                } else {
                    val night = (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
                        Configuration.UI_MODE_NIGHT_YES
                    setInt(R.id.card, "setBackgroundColor", noteTileArgb(hueIndex, dark = night))
                }
                setTextViewText(R.id.note_title, title.take(128))
                setTextViewText(R.id.note_meta, meta)
                show(R.id.note_meta, meta.isNotEmpty())
                show(R.id.note_preview, !showTasks && preview && detail.isNotBlank() && detail != title)
                setTextViewText(R.id.note_preview, detail.take(180))
                if (legacy == null) setOnClickFillInIntent(R.id.card, Intent().putExtra("note", note.id))
                else setOnClickPendingIntent(R.id.card, open(context, note.id))
                listOf(R.id.first_task, R.id.second_task).forEachIndexed { index, view ->
                    val task = if (showTasks) note.taskPreviews.getOrNull(index) else null
                    show(view, task != null)
                    if (task != null) quickTask(context, view, note, task, legacy)
                }
            }
        }

        private fun RemoteViews.quickTask(
            context: Context, view: Int, note: FfiNoteSummary, task: FfiChecklistItem, legacy: Intent?,
        ) {
            val intent = (legacy?.let { Intent(it) } ?: Intent())
                .putExtra("note", note.id).putExtra("revision", note.updatedAtEpochMs)
                .putExtra("label", task.label.take(256)).putExtra("checked", task.checked).putExtra("index", task.index.toInt())
            setTextViewText(view, task.label.take(140))
            val action = if (task.checked) R.string.widget_uncheck else R.string.widget_check
            setContentDescription(view, context.getString(action, task.label.take(140)))
            val icon = if (task.checked) R.drawable.widget_checked else R.drawable.widget_unchecked
            setTextViewCompoundDrawablesRelative(view, icon, 0, 0, 0)
            if (legacy == null) setOnClickFillInIntent(view, intent)
            else {
                intent.data = Uri.parse("aeronote://task/${note.id}/${task.index}/${note.updatedAtEpochMs}/${task.checked}")
                setOnClickPendingIntent(view, PendingIntent.getBroadcast(
                    context, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
            }
        }

        private fun RemoteViews.show(id: Int, visible: Boolean) =
            setViewVisibility(id, if (visible) View.VISIBLE else View.GONE)
    }
}

internal class WidgetLayout(width: Int, height: Int) {
    val stackedActions = width in 120..179 && height >= 122
    val showTitle = width >= 210
    val showFeed = width >= 180 && height >= 122
    val showPreview = showFeed && height >= 200
    val showTasks = width >= 240 && height >= 300

    fun checklist(notes: List<FfiNoteSummary>) =
        if (showTasks) notes.firstOrNull { it.pinned && it.taskPreviews.isNotEmpty() } else null
}
