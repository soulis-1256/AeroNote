package app.aeronote.data

import android.content.Context
import android.util.Base64
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map

private val Context.aeroNoteDataStore: DataStore<Preferences> by preferencesDataStore(
    name = "aeronote_android_prefs"
)

data class AndroidPreferences(
    val dynamicColor: Boolean = false,
    val checkForUpdates: Boolean = false,
    val biometricEnabled: Boolean = false,
    val hasWrappedDek: Boolean = false,
)

class PreferencesStore(private val context: Context) {
    private object Keys {
        val CHECK_UPDATES = booleanPreferencesKey("check_for_updates")
        val DYNAMIC_COLOR = booleanPreferencesKey("dynamic_color")
        val BIOMETRIC_ENABLED = booleanPreferencesKey("biometric_enabled")
        val WRAPPED_DEK_CIPHERTEXT = stringPreferencesKey("wrapped_dek_ct")
        val WRAPPED_DEK_IV = stringPreferencesKey("wrapped_dek_iv")
    }

    val preferences: Flow<AndroidPreferences> = context.aeroNoteDataStore.data.map { prefs ->
        AndroidPreferences(
            checkForUpdates = prefs[Keys.CHECK_UPDATES] ?: false,
            dynamicColor = prefs[Keys.DYNAMIC_COLOR] ?: false,
            biometricEnabled = prefs[Keys.BIOMETRIC_ENABLED] ?: false,
            hasWrappedDek = !prefs[Keys.WRAPPED_DEK_CIPHERTEXT].isNullOrEmpty() &&
                !prefs[Keys.WRAPPED_DEK_IV].isNullOrEmpty(),
        )
    }

    suspend fun setCheckForUpdates(enabled: Boolean) {
        context.aeroNoteDataStore.edit { it[Keys.CHECK_UPDATES] = enabled }
    }

    suspend fun setDynamicColor(enabled: Boolean) {
        context.aeroNoteDataStore.edit { it[Keys.DYNAMIC_COLOR] = enabled }
    }

    suspend fun saveWrappedDek(ciphertext: ByteArray, iv: ByteArray) {
        context.aeroNoteDataStore.edit {
            it[Keys.WRAPPED_DEK_CIPHERTEXT] = Base64.encodeToString(ciphertext, Base64.NO_WRAP)
            it[Keys.WRAPPED_DEK_IV] = Base64.encodeToString(iv, Base64.NO_WRAP)
            it[Keys.BIOMETRIC_ENABLED] = true
        }
    }

    suspend fun loadWrappedDek(): Pair<ByteArray, ByteArray>? {
        val prefs = context.aeroNoteDataStore.data.first()
        val ct = prefs[Keys.WRAPPED_DEK_CIPHERTEXT] ?: return null
        val iv = prefs[Keys.WRAPPED_DEK_IV] ?: return null
        return runCatching {
            Base64.decode(ct, Base64.NO_WRAP) to Base64.decode(iv, Base64.NO_WRAP)
        }.getOrNull()
    }

    suspend fun clearBiometric() {
        context.aeroNoteDataStore.edit {
            it[Keys.BIOMETRIC_ENABLED] = false
            it.remove(Keys.WRAPPED_DEK_CIPHERTEXT)
            it.remove(Keys.WRAPPED_DEK_IV)
        }
    }
}
