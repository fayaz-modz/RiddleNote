package com.snauts.riddlenote

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.storage.StorageManager
import android.provider.DocumentsContract
import android.provider.Settings
import androidx.activity.result.ActivityResult
import app.tauri.PermissionState
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

@TauriPlugin(
  permissions = [
    Permission(
      strings = [
        Manifest.permission.READ_EXTERNAL_STORAGE,
        Manifest.permission.WRITE_EXTERNAL_STORAGE
      ],
      alias = "storage"
    )
  ]
)
class StoragePermissionPlugin(private val activity: Activity) : Plugin(activity) {

  private fun hasStorageAccess(): Boolean {
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      Environment.isExternalStorageManager()
    } else {
      getPermissionState("storage") == PermissionState.GRANTED
    }
  }

  @Command
  fun pickDirectory(invoke: Invoke) {
    if (hasStorageAccess()) {
      launchFolderPicker(invoke)
      return
    }

    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      try {
        val intent = Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION).apply {
          data = Uri.parse("package:${activity.packageName}")
        }
        startActivityForResult(invoke, intent, "onStorageSettingsResult")
      } catch (_: ActivityNotFoundException) {
        val fallback = Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)
        startActivityForResult(invoke, fallback, "onStorageSettingsResult")
      }
    } else {
      requestPermissionForAlias("storage", invoke, "onLegacyStoragePermission")
    }
  }

  @ActivityCallback
  fun onStorageSettingsResult(invoke: Invoke, @Suppress("UNUSED_PARAMETER") result: ActivityResult) {
    if (hasStorageAccess()) {
      launchFolderPicker(invoke)
    } else {
      invoke.reject("All files access permission is required to open custom folders.")
    }
  }

  @PermissionCallback
  fun onLegacyStoragePermission(invoke: Invoke) {
    if (hasStorageAccess()) {
      launchFolderPicker(invoke)
    } else {
      invoke.reject("Storage permission is required to open custom folders.")
    }
  }

  private fun launchFolderPicker(invoke: Invoke) {
    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
      addFlags(
        Intent.FLAG_GRANT_READ_URI_PERMISSION or
          Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
          Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
      )
    }
    startActivityForResult(invoke, intent, "onFolderPicked")
  }

  @ActivityCallback
  fun onFolderPicked(invoke: Invoke, result: ActivityResult) {
    val uri = result.data?.data
    if (result.resultCode != Activity.RESULT_OK || uri == null) {
      val ret = JSObject()
      ret.put("cancelled", true)
      invoke.resolve(ret)
      return
    }

    val resolved = resolveTreeUriToPath(uri)
    if (resolved == null) {
      invoke.reject("Please select a local device storage folder (cloud/virtual providers are not supported).")
      return
    }

    val dir = File(resolved)
    if (!dir.exists() || !dir.isDirectory) {
      invoke.reject("Selected folder is not accessible on the local filesystem: $resolved")
      return
    }

    val ret = JSObject()
    ret.put("path", resolved)
    ret.put("cancelled", false)
    invoke.resolve(ret)
  }

  private fun resolveTreeUriToPath(uri: Uri): String? {
    val docId = try {
      DocumentsContract.getTreeDocumentId(uri)
    } catch (_: Exception) {
      return null
    } ?: return null

    if (docId.startsWith("raw:")) {
      return docId.removePrefix("raw:")
    }

    val parts = docId.split(":", limit = 2)
    val volumeId = parts[0]
    val relPath = if (parts.size > 1) parts[1].trimStart('/') else ""

    val basePath = if (volumeId.equals("primary", ignoreCase = true)) {
      Environment.getExternalStorageDirectory().absolutePath
    } else if (uri.authority == "com.android.externalstorage.documents") {
      resolveVolumePath(volumeId) ?: return null
    } else {
      return null
    }

    return if (relPath.isEmpty()) basePath else "$basePath/$relPath"
  }

  private fun resolveVolumePath(volumeId: String): String? {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      val sm = activity.getSystemService(Context.STORAGE_SERVICE) as? StorageManager
      val match = sm?.storageVolumes?.firstOrNull { vol ->
        vol.uuid?.equals(volumeId, ignoreCase = true) == true
      }
      val dir = match?.directory?.absolutePath
      if (!dir.isNullOrEmpty()) return dir
    }
    val fallback = File("/storage/$volumeId")
    return if (fallback.exists() && fallback.isDirectory) fallback.absolutePath else null
  }

  @Command
  fun writeContentUri(invoke: Invoke) {
    try {
      val args = invoke.getArgs()
      val uriStr = args.getString("uri")
      val dataB64 = args.getString("dataB64")
      if (uriStr.isNullOrEmpty() || dataB64 == null) {
        invoke.reject("Missing uri or dataB64")
        return
      }
      val bytes = android.util.Base64.decode(dataB64, android.util.Base64.DEFAULT)
      val uri = Uri.parse(uriStr)
      val stream = activity.contentResolver.openOutputStream(uri, "wt")
        ?: activity.contentResolver.openOutputStream(uri)
        ?: run {
          invoke.reject("Could not open output stream for $uriStr")
          return
        }
      stream.use { it.write(bytes) }
      invoke.resolve()
    } catch (e: Exception) {
      invoke.reject("Failed to write content URI: ${e.message}")
    }
  }
}
