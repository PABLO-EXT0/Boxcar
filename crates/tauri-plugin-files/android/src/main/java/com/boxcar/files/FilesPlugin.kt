package com.boxcar.files

import android.Manifest
import android.app.Activity
import android.app.ActivityManager
import android.app.AlertDialog
import android.app.DownloadManager
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ContentUris
import android.content.ContentValues
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.PowerManager
import android.os.StatFs
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.provider.Settings
import android.webkit.MimeTypeMap
import android.webkit.WebView
import android.view.WindowManager
import androidx.activity.result.ActivityResult
import androidx.core.content.FileProvider
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.util.concurrent.Executors

@InvokeArg
class IdArgs {
    lateinit var id: String
}

@InvokeArg
class CreateArgs {
    var dirs: Array<String> = arrayOf()
    lateinit var name: String
    var destination: String = "auto"
}

@InvokeArg
class StartArgs {
    var title: String = ""
    var text: String = ""
    var screenOn: Boolean = false
}

@InvokeArg
class UpdateArgs {
    var text: String = ""
    var percent: Int = -1
}

@InvokeArg
class InstallArgs {
    lateinit var path: String
}

@InvokeArg
class ShelfArgs {
    lateinit var at: String
    var sent: Boolean = false
    var folder: Boolean = false
    var types: Array<String> = arrayOf()
}

@InvokeArg
class ShareArgs {
    lateinit var target: String
    lateinit var name: String
    var items: Array<ShelfArgs> = arrayOf()
    var types: Array<String> = arrayOf()
}

@InvokeArg
class PageArgs {
    lateinit var page: String
}

@InvokeArg
class CheckArgs {
    var items: Array<ShelfArgs> = arrayOf()
}

private const val APP_FOLDER = "Boxcar"
private const val STORE = "space.vortexmc.orbit"
// More addresses than this do not fit in one hand-over.
private const val MOST_SHARED = 500
private const val TAKEN = "com.boxcar.files.TAKEN"
private const val APK = "application/vnd.android.package-archive"

@TauriPlugin(
    permissions = [
        Permission(strings = [Manifest.permission.POST_NOTIFICATIONS], alias = "notifications")
    ]
)
class FilesPlugin(private val activity: Activity) : Plugin(activity) {
    // Commands arrive on the main thread; anything that touches storage leaves it.
    private val io = Executors.newSingleThreadExecutor()
    private val resolver get() = activity.contentResolver
    private var picking = false

    // Shared by the two instances of this plugin, so that a share is read once.
    private companion object {
        val shared = mutableListOf<Uri>()
    }

    override fun load(webView: WebView) {
        collect(activity.intent)
    }

    override fun onNewIntent(intent: Intent) {
        collect(intent)
    }

    /** Notes the files of a "Share" from another app. */
    private fun collect(intent: Intent?) {
        if (intent == null) return
        if (intent.action != Intent.ACTION_SEND && intent.action != Intent.ACTION_SEND_MULTIPLE) return
        // Reopening from Recents repeats an old share, whose leave has ended.
        if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        if (intent.getBooleanExtra(TAKEN, false)) return
        intent.putExtra(TAKEN, true)
        val uris = try {
            streams(intent)
        } catch (e: Exception) {
            listOf()
        }
        synchronized(shared) { shared.addAll(uris.filter { foreign(it) }) }
    }

    @Suppress("DEPRECATION") // the typed forms need Android 13
    private fun streams(intent: Intent): List<Uri> {
        val uris = if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
            intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
        } else {
            listOfNotNull(intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
        }
        if (uris.isNotEmpty()) return uris.filterNotNull()
        val clip = intent.clipData ?: return listOf()
        return (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
    }

    /**
     * Whether another app serves this address. Boxcar can read its own files,
     * pairing keys included, so another app must not be able to name them; a
     * `file:` address could do the same.
     */
    private fun foreign(uri: Uri): Boolean {
        if (uri.scheme != "content") return false
        val authority = uri.authority?.substringAfterLast('@') ?: return false
        if (authority.startsWith(activity.packageName)) return false
        val provider = activity.packageManager.resolveContentProvider(authority, 0)
        return provider?.packageName != activity.packageName
    }

    @Command
    fun takeShared(invoke: Invoke) {
        val uris = synchronized(shared) { shared.toList().also { shared.clear() } }
        background(invoke) { describe(uris) }
    }

    /** The name and size of each address, as the picker gives them. */
    private fun describe(uris: List<Uri>): JSObject {
        val files = JSArray()
        var skipped = 0
        for (uri in uris) {
            try {
                val columns = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
                resolver.query(uri, columns, null, null, null)!!.use {
                    check(it.moveToFirst())
                    var size = if (it.isNull(1)) null else it.getLong(1)
                    if (size == null) {
                        size = resolver.openFileDescriptor(uri, "r")?.use { f ->
                            f.statSize.takeIf { bytes -> bytes >= 0 }
                        }
                    }
                    files.put(entry(uri, it.getString(0), listOf(), size))
                }
            } catch (e: Exception) {
                skipped++
            }
        }
        return picked(files, skipped)
    }

    // Handing received files to another app

    @Command
    fun share(invoke: Invoke) {
        val args = invoke.parseArgs(ShareArgs::class.java)
        background(invoke) {
            val result = JSObject()
            try {
                @Suppress("DEPRECATION")
                activity.packageManager.getPackageInfo(args.target, 0)
            } catch (e: PackageManager.NameNotFoundException) {
                return@background result.put("missing", true)
            }
            val uris = ArrayList<Uri>()
            val kinds = mutableSetOf<String>()
            var leftOut = 0
            for (item in args.items) {
                if (item.sent) continue
                val found = if (item.folder) inFolder(item.at) else {
                    listOfNotNull(find(item)?.let { it to item.at.substringAfterLast('/') })
                }
                if (found.isEmpty()) leftOut++
                for ((uri, name) in found) {
                    val extension = name.substringAfterLast('.', "").lowercase()
                    if (extension in args.types && uris.size < MOST_SHARED) {
                        uris.add(uri)
                        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)
                        kinds.add(mime?.substringBefore('/') ?: "*")
                    } else {
                        leftOut++
                    }
                }
            }
            check(uris.isNotEmpty()) { "There is nothing there that ${args.name} takes." }
            val kind = kinds.singleOrNull()?.takeIf { it == "image" || it == "video" }
            val intent = Intent(
                if (uris.size == 1) Intent.ACTION_SEND else Intent.ACTION_SEND_MULTIPLE
            )
                .setPackage(args.target)
                .setType(if (kind == null) "*/*" else "$kind/*")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            if (uris.size == 1) intent.putExtra(Intent.EXTRA_STREAM, uris[0])
            else intent.putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris)
            // The read leave travels with the clip.
            val clip = ClipData.newRawUri("", uris[0])
            uris.drop(1).forEach { clip.addItem(ClipData.Item(it)) }
            intent.clipData = clip
            try {
                activity.startActivity(intent)
            } catch (e: ActivityNotFoundException) {
                throw IllegalStateException("Update ${args.name}: this version cannot take files from Boxcar.")
            }
            result.put("sent", uris.size)
            result.put("leftOut", leftOut)
        }
    }

    /** Every received file below a folder, with its name. */
    private fun inFolder(name: String): List<Pair<Uri, String>> {
        val columns = arrayOf(MediaStore.MediaColumns._ID, MediaStore.MediaColumns.DISPLAY_NAME)
        val found = mutableListOf<Pair<Uri, String>>()
        resolver.query(downloads, columns, BELOW, arrayOf(below(name)), null)?.use {
            while (it.moveToNext()) {
                found.add(ContentUris.withAppendedId(downloads, it.getLong(0)) to it.getString(1))
            }
        }
        return found
    }

    @Command
    fun getApp(invoke: Invoke) {
        val args = invoke.parseArgs(PageArgs::class.java)
        try {
            val store = activity.packageManager.getLaunchIntentForPackage(STORE)
            activity.startActivity(
                store ?: Intent(Intent.ACTION_VIEW, Uri.parse(args.page))
            )
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("Get it from ${args.page}")
        }
    }

    private fun background(invoke: Invoke, work: () -> JSObject) {
        io.execute {
            try {
                invoke.resolve(work())
            } catch (e: Exception) {
                invoke.reject(e.message ?: e.toString())
            }
        }
    }

    // Updates

    /** Hands a checked update to Android's installer, which asks the user. */
    @Command
    fun installApk(invoke: Invoke) {
        try {
            val file = File(invoke.parseArgs(InstallArgs::class.java).path).canonicalFile
            require(file.path.startsWith(activity.cacheDir.canonicalPath + File.separator)) {
                "Not an update file"
            }
            val result = JSObject()
            if (!activity.packageManager.canRequestPackageInstalls()) {
                activity.startActivity(
                    Intent(
                        Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.parse("package:${activity.packageName}")
                    )
                )
                result.put("started", false)
            } else {
                val uri = FileProvider.getUriForFile(
                    activity, "${activity.packageName}.fileprovider", file
                )
                activity.startActivity(
                    Intent(Intent.ACTION_VIEW)
                        .setDataAndType(uri, "application/vnd.android.package-archive")
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                )
                result.put("started", true)
            }
            invoke.resolve(result)
        } catch (e: Exception) {
            invoke.reject(e.message ?: e.toString())
        }
    }

    // Picking

    @Command
    fun pickFiles(invoke: Invoke) {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType("*/*")
            .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        pick(invoke, intent, "filesPicked")
    }

    @Command
    fun pickFolder(invoke: Invoke) {
        pick(invoke, Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), "folderPicked")
    }

    private fun pick(invoke: Invoke, intent: Intent, callback: String) {
        if (picking) {
            invoke.reject("A picker is already open")
            return
        }
        // Only what is on the phone: cloud files need the internet.
        intent.putExtra(Intent.EXTRA_LOCAL_ONLY, true)
        picking = true
        try {
            startActivityForResult(invoke, intent, callback)
        } catch (e: Exception) {
            picking = false
            invoke.reject(e.message ?: e.toString())
        }
    }

    @ActivityCallback
    fun filesPicked(invoke: Invoke, result: ActivityResult) {
        picking = false
        val data = result.data.takeIf { result.resultCode == Activity.RESULT_OK }
        val uris = mutableListOf<Uri>()
        val clip = data?.clipData
        if (clip != null) {
            for (i in 0 until clip.itemCount) uris.add(clip.getItemAt(i).uri)
        } else {
            data?.data?.let { uris.add(it) }
        }
        background(invoke) {
            val files = JSArray()
            var skipped = 0
            for (uri in uris) {
                try {
                    val columns = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
                    resolver.query(uri, columns, null, null, null)!!.use {
                        check(it.moveToFirst())
                        val size = if (it.isNull(1)) null else it.getLong(1)
                        files.put(entry(uri, it.getString(0), listOf(), size))
                    }
                } catch (e: Exception) {
                    skipped++
                }
            }
            picked(files, skipped)
        }
    }

    @ActivityCallback
    fun folderPicked(invoke: Invoke, result: ActivityResult) {
        picking = false
        val tree = result.data?.data.takeIf { result.resultCode == Activity.RESULT_OK }
        background(invoke) {
            if (tree == null) picked(JSArray(), 0) else walk(tree)
        }
    }

    private fun walk(tree: Uri): JSObject {
        val rootId = DocumentsContract.getTreeDocumentId(tree)
        val root = DocumentsContract.buildDocumentUriUsingTree(tree, rootId)
        val rootName = resolver
            .query(root, arrayOf(Document.COLUMN_DISPLAY_NAME), null, null, null)!!
            .use {
                check(it.moveToFirst()) { "The folder cannot be read" }
                it.getString(0)
            }

        val files = JSArray()
        var skipped = 0
        val folders = ArrayDeque<Pair<String, List<String>>>()
        folders.add(rootId to listOf(rootName))
        val columns = arrayOf(
            Document.COLUMN_DOCUMENT_ID,
            Document.COLUMN_DISPLAY_NAME,
            Document.COLUMN_MIME_TYPE,
            Document.COLUMN_SIZE,
            Document.COLUMN_FLAGS,
        )
        while (folders.isNotEmpty()) {
            val (folder, dirs) = folders.removeFirst()
            try {
                val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, folder)
                resolver.query(children, columns, null, null, null)!!.use {
                    while (it.moveToNext()) {
                        val id = it.getString(0)
                        val name = it.getString(1)
                        when {
                            it.getString(2) == Document.MIME_TYPE_DIR ->
                                folders.add(id to dirs + name)
                            // A virtual document has no bytes to send.
                            it.getInt(4) and Document.FLAG_VIRTUAL_DOCUMENT != 0 -> skipped++
                            else -> {
                                val uri = DocumentsContract.buildDocumentUriUsingTree(tree, id)
                                val size = if (it.isNull(3)) null else it.getLong(3)
                                files.put(entry(uri, name, dirs, size))
                            }
                        }
                    }
                }
            } catch (e: Exception) {
                skipped++
            }
        }
        return picked(files, skipped)
    }

    private fun entry(uri: Uri, name: String, dirs: List<String>, size: Long?): JSObject {
        val folders = JSArray()
        dirs.forEach { folders.put(it) }
        val file = JSObject()
        file.put("id", uri.toString())
        file.put("name", name)
        file.put("dirs", folders)
        if (size != null) file.put("size", size)
        return file
    }

    private fun picked(files: JSArray, skipped: Int): JSObject {
        val result = JSObject()
        result.put("files", files)
        result.put("skipped", skipped)
        return result
    }

    // Reading and saving

    /** Opens a descriptor and gives it away: Rust closes it. */
    private fun open(uri: Uri, mode: String): JSObject {
        val descriptor = resolver.openFileDescriptor(uri, mode)
            ?: throw IllegalStateException("The file cannot be opened")
        val result = JSObject()
        result.put("fd", descriptor.detachFd())
        result.put("id", uri.toString())
        return result
    }

    @Command
    fun openRead(invoke: Invoke) {
        val args = invoke.parseArgs(IdArgs::class.java)
        background(invoke) { open(Uri.parse(args.id), "r") }
    }

    @Command
    fun reopen(invoke: Invoke) {
        val args = invoke.parseArgs(IdArgs::class.java)
        background(invoke) { open(ownUri(args.id), "rw") }
    }

    @Command
    fun create(invoke: Invoke) {
        val args = invoke.parseArgs(CreateArgs::class.java)
        background(invoke) {
            val extension = args.name.substringAfterLast('.', "").lowercase()
            val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)
                ?: "application/octet-stream"
            val toGallery = when (args.destination) {
                "downloads" -> false
                "gallery" -> true
                else -> args.dirs.isEmpty()
            }
            val volume = MediaStore.VOLUME_EXTERNAL_PRIMARY
            val (collection, base) = when {
                toGallery && mime.startsWith("image/") ->
                    MediaStore.Images.Media.getContentUri(volume) to Environment.DIRECTORY_PICTURES
                toGallery && mime.startsWith("video/") ->
                    MediaStore.Video.Media.getContentUri(volume) to Environment.DIRECTORY_MOVIES
                else ->
                    MediaStore.Downloads.getContentUri(volume) to Environment.DIRECTORY_DOWNLOADS
            }
            val values = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, args.name)
                put(MediaStore.MediaColumns.MIME_TYPE, mime)
                put(
                    MediaStore.MediaColumns.RELATIVE_PATH,
                    (listOf(base, APP_FOLDER) + args.dirs).joinToString("/") + "/",
                )
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }
            // MediaStore picks "name (1)" itself, but gives up after 32 of one name.
            val uri = try {
                resolver.insert(collection, values)!!
            } catch (e: Exception) {
                values.put(MediaStore.MediaColumns.DISPLAY_NAME, stamped(args.name))
                resolver.insert(collection, values)
                    ?: throw IllegalStateException("The file cannot be created")
            }
            try {
                open(uri, "rw")
            } catch (e: Exception) {
                resolver.delete(uri, null, null)
                throw e
            }
        }
    }

    @Command
    fun finish(invoke: Invoke) {
        val args = invoke.parseArgs(IdArgs::class.java)
        background(invoke) {
            val uri = ownUri(args.id)
            val values = ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }
            val updated = try {
                resolver.update(uri, values, null, null)
            } catch (e: Exception) {
                // The name was taken while this file was on its way.
                values.put(MediaStore.MediaColumns.DISPLAY_NAME, stamped(nameAndPath(uri).first))
                resolver.update(uri, values, null, null)
            }
            check(updated == 1) { "The received file is gone" }
            val (name, path) = nameAndPath(uri)
            val result = JSObject()
            result.put("name", name)
            result.put("location", path.trimEnd('/'))
            result
        }
    }

    @Command
    fun discard(invoke: Invoke) {
        val args = invoke.parseArgs(IdArgs::class.java)
        background(invoke) {
            resolver.delete(ownUri(args.id), null, null)
            JSObject()
        }
    }

    /** Writing and deleting are only for files this plugin created. */
    private fun ownUri(id: String): Uri {
        val uri = Uri.parse(id)
        require(uri.authority == MediaStore.AUTHORITY) { "Not a received file" }
        return uri
    }

    private fun nameAndPath(uri: Uri): Pair<String, String> {
        val columns = arrayOf(
            MediaStore.MediaColumns.DISPLAY_NAME,
            MediaStore.MediaColumns.RELATIVE_PATH,
        )
        return resolver.query(uri, columns, null, null, null)!!.use {
            check(it.moveToFirst()) { "The received file is gone" }
            it.getString(0) to it.getString(1)
        }
    }

    private fun stamped(name: String): String {
        val dot = name.lastIndexOf('.').takeIf { it > 0 } ?: name.length
        return name.substring(0, dot) + " " + System.currentTimeMillis() + name.substring(dot)
    }

    @Command
    fun freeSpace(invoke: Invoke) {
        background(invoke) {
            val result = JSObject()
            @Suppress("DEPRECATION") // only used to name the volume
            val storage = Environment.getExternalStorageDirectory()
            result.put("bytes", StatFs(storage.path).availableBytes)
            result
        }
    }

    // The shelf

    /** Keeps read access to a picked file for after a restart, where Android allows. */
    @Command
    fun keepAccess(invoke: Invoke) {
        val args = invoke.parseArgs(IdArgs::class.java)
        background(invoke) {
            val kept = try {
                resolver.takePersistableUriPermission(
                    Uri.parse(args.id), Intent.FLAG_GRANT_READ_URI_PERMISSION
                )
                true
            } catch (e: SecurityException) {
                false
            }
            JSObject().apply { put("kept", kept) }
        }
    }

    @Command
    fun check(invoke: Invoke) {
        val args = invoke.parseArgs(CheckArgs::class.java)
        background(invoke) {
            val items = JSArray()
            for (item in args.items) {
                val there = try {
                    if (item.folder) folderThere(item.at) else find(item)?.let { readable(it) } == true
                } catch (e: Exception) {
                    false
                }
                items.put(JSObject().apply {
                    put("there", there)
                    put("open", there && !item.folder)
                })
            }
            JSObject().apply { put("items", items) }
        }
    }

    /**
     * Hands a file to whatever app opens its kind, with leave to read that one
     * file. Only the kinds in `types` are opened. An APK goes to Android's
     * installer, after the user says yes here.
     */
    @Command
    fun openItem(invoke: Invoke) {
        val item = invoke.parseArgs(ShelfArgs::class.java)
        io.execute {
            try {
                val uri = find(item)?.takeIf { readable(it) }
                    ?: throw IllegalStateException("That file is not there any more.")
                val name = if (item.sent) displayName(uri) else item.at.substringAfterLast('/')
                val extension = name.substringAfterLast('.', "").lowercase()
                check(name.lastIndexOf('.') > 0 && extension in item.types) {
                    "That is not opened from here, to be safe."
                }
                if (extension == "apk") {
                    confirmInstall(invoke, uri, item.sent)
                } else {
                    val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)
                        ?: "*/*"
                    view(uri, mime)
                    invoke.resolve()
                }
            } catch (e: Exception) {
                invoke.reject(e.message ?: e.toString())
            }
        }
    }

    private fun confirmInstall(invoke: Invoke, uri: Uri, sent: Boolean) {
        activity.runOnUiThread {
            try {
                val question = if (sent) "Install this app?"
                else "This app came from the other device. Install it?"
                AlertDialog.Builder(activity)
                    .setMessage(question)
                    .setPositiveButton("Install") { _, _ -> install(invoke, uri) }
                    .setNegativeButton("Cancel") { _, _ -> invoke.resolve() }
                    .setOnCancelListener { invoke.resolve() }
                    .show()
            } catch (e: Exception) {
                invoke.reject(e.message ?: e.toString())
            }
        }
    }

    private fun install(invoke: Invoke, uri: Uri) {
        try {
            if (!activity.packageManager.canRequestPackageInstalls()) {
                activity.startActivity(
                    Intent(
                        Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.parse("package:${activity.packageName}")
                    )
                )
                throw IllegalStateException("Allow installs from Boxcar, then press Open again.")
            }
            view(uri, APK)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject(e.message ?: e.toString())
        }
    }

    private fun view(uri: Uri, mime: String) {
        try {
            activity.startActivity(
                Intent(Intent.ACTION_VIEW)
                    .setDataAndType(uri, mime)
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            )
        } catch (e: ActivityNotFoundException) {
            throw IllegalStateException("No app on this phone opens this kind of file.")
        }
    }

    @Command
    fun showDownloads(invoke: Invoke) {
        try {
            activity.startActivity(Intent(DownloadManager.ACTION_VIEW_DOWNLOADS))
            invoke.resolve()
        } catch (e: ActivityNotFoundException) {
            invoke.reject("Open the Files app: received files are in Download/Boxcar.")
        }
    }

    private val downloads get() =
        MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)

    private fun received(folders: String) =
        "${Environment.DIRECTORY_DOWNLOADS}/$APP_FOLDER/$folders"

    /** A sent item's own address, or the received file of that path. */
    private fun find(item: ShelfArgs): Uri? {
        if (item.sent) return Uri.parse(item.at).takeIf { it.scheme == "content" }
        val slash = item.at.lastIndexOf('/')
        val folders = if (slash < 0) "" else item.at.substring(0, slash + 1)
        val selection = "${MediaStore.MediaColumns.RELATIVE_PATH} = ? AND " +
            "${MediaStore.MediaColumns.DISPLAY_NAME} = ?"
        val values = arrayOf(received(folders), item.at.substring(slash + 1))
        return resolver.query(
            downloads, arrayOf(MediaStore.MediaColumns._ID), selection, values, null
        )?.use {
            if (it.moveToFirst()) ContentUris.withAppendedId(downloads, it.getLong(0)) else null
        }
    }

    private val BELOW get() = "${MediaStore.MediaColumns.RELATIVE_PATH} LIKE ? ESCAPE '\\'"

    private fun below(name: String): String = received("$name/")
        .replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"

    private fun folderThere(name: String): Boolean = resolver.query(
        downloads, arrayOf(MediaStore.MediaColumns._ID), BELOW, arrayOf(below(name)), null,
    )?.use { it.moveToFirst() } == true

    private fun readable(uri: Uri): Boolean =
        resolver.openFileDescriptor(uri, "r")?.use { true } == true

    private fun displayName(uri: Uri): String =
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        } ?: ""

    // Keeping the transfer alive

    @Command
    fun startTransfer(invoke: Invoke) {
        val args = invoke.parseArgs(StartArgs::class.java)
        try {
            keepScreenOn(args.screenOn)
            TransferService.start(activity.applicationContext, args.title, args.text)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject(e.message ?: e.toString())
        }
    }

    @Command
    fun updateTransfer(invoke: Invoke) {
        val args = invoke.parseArgs(UpdateArgs::class.java)
        TransferService.update(activity.applicationContext, args.text, args.percent)
        invoke.resolve()
    }

    @Command
    fun stopTransfer(invoke: Invoke) {
        keepScreenOn(false)
        TransferService.stop(activity.applicationContext)
        invoke.resolve()
    }

    /**
     * Holds only while the activity is on screen, and the power button still
     * turns the screen off. It only stops the screen timing out.
     */
    private fun keepScreenOn(on: Boolean) {
        activity.runOnUiThread {
            if (on) activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            else activity.window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
    }

    /** What the phone is doing, to explain a dropped link. */
    @Command
    fun phoneState(invoke: Invoke) {
        val power = activity.getSystemService(PowerManager::class.java)
        val process = ActivityManager.RunningAppProcessInfo()
        ActivityManager.getMyMemoryState(process)
        val result = JSObject()
        result.put("screenOn", power.isInteractive)
        result.put(
            "onScreen",
            process.importance <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND,
        )
        result.put("powerSave", power.isPowerSaveMode)
        result.put("batteryLimited", !power.isIgnoringBatteryOptimizations(activity.packageName))
        TransferService.error?.let { result.put("serviceError", it) }
        invoke.resolve(result)
    }

    @Command
    fun requestNotifications(invoke: Invoke) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
        ) {
            invoke.resolve()
        } else {
            requestPermissionForAlias("notifications", invoke, "notificationsAnswered")
        }
    }

    @PermissionCallback
    fun notificationsAnswered(invoke: Invoke) {
        invoke.resolve()
    }
}
