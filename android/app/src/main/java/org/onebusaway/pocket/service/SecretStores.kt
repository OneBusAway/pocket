package org.onebusaway.pocket.service

import android.content.Context
import android.content.SharedPreferences
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import java.util.Base64
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.onebusaway.pocket.core.SecretException
import org.onebusaway.pocket.core.SecretStore

/** Seals text so that only this phone can read it back. */
interface Sealer {
    fun seal(text: String): String

    /**
     * The text [sealed] was made from, or null if it can never be read
     * again: this phone's key for it is gone, or it was sealed by another.
     */
    fun open(sealed: String): String?
}

/** Sealed text by name, kept between launches. */
interface SealedValues {
    fun get(name: String): String?

    /** False if the value couldn't be saved. */
    fun put(name: String, sealed: String?): Boolean
}

/**
 * Keeps the core's secrets (feed API keys) sealed, instead of as plain
 * text in `state.json`. A value that can never be read again counts as
 * none saved, so the app asks for the key again.
 */
class SealedSecretStore(private val values: SealedValues, private val sealer: Sealer) : SecretStore {
    override fun get(key: String): String? = orUnavailable { values.get(key)?.let(sealer::open) }

    override fun set(key: String, value: String) = orUnavailable { save(key, sealer.seal(value)) }

    override fun remove(key: String) = orUnavailable { save(key, null) }

    private fun save(key: String, sealed: String?) {
        if (!values.put(key, sealed)) throw SecretException.Unavailable("the value couldn't be saved")
    }

    private fun <T> orUnavailable(work: () -> T): T = try {
        work()
    } catch (e: SecretException) {
        throw e
    } catch (e: Exception) {
        // Never the value itself: only what went wrong.
        throw SecretException.Unavailable(e.javaClass.simpleName)
    }

    companion object {
        /** The app's store, for it and its widget alike: sealed by the Android Keystore. */
        fun forApp(context: Context): SecretStore = SealedSecretStore(
            PreferencesSealedValues(context.getSharedPreferences("feed-secrets", Context.MODE_PRIVATE)),
            KeystoreSealer(),
        )
    }
}

/** Saved before returning: the core writes `state.json` only once the key is kept. */
class PreferencesSealedValues(private val prefs: SharedPreferences) : SealedValues {
    override fun get(name: String): String? = prefs.getString(name, null)

    override fun put(name: String, sealed: String?): Boolean =
        prefs.edit().apply { if (sealed == null) remove(name) else putString(name, sealed) }.commit()
}

/**
 * Seals with an AES key that the Android Keystore makes and keeps: it
 * never leaves the phone (or its secure hardware, where there is some),
 * and isn't copied to a new phone.
 */
class KeystoreSealer(private val alias: String = "org.onebusaway.pocket.feed") : Sealer {
    override fun seal(text: String): String {
        val cipher = Cipher.getInstance(AES_GCM)
        cipher.init(Cipher.ENCRYPT_MODE, key() ?: newKey())
        // The Keystore picks a new nonce each time; it's needed to open.
        return Base64.getEncoder().encodeToString(cipher.iv + cipher.doFinal(text.toByteArray()))
    }

    override fun open(sealed: String): String? {
        val bytes = try {
            Base64.getDecoder().decode(sealed)
        } catch (_: IllegalArgumentException) {
            return null
        }
        if (bytes.size < NONCE_BYTES) return null
        val key = key() ?: return null
        val cipher = Cipher.getInstance(AES_GCM)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, bytes, 0, NONCE_BYTES))
        return try {
            String(cipher.doFinal(bytes, NONCE_BYTES, bytes.size - NONCE_BYTES))
        } catch (_: AEADBadTagException) {
            // Sealed with a key this phone no longer has.
            null
        }
    }

    private fun key(): SecretKey? =
        KeyStore.getInstance(KEYSTORE).apply { load(null) }.getKey(alias, null) as? SecretKey

    private fun newKey(): SecretKey = synchronized(lock) {
        // Making a key replaces one of the same name: look again first.
        key() ?: KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE).run {
            init(
                KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build(),
            )
            generateKey()
        }
    }

    private companion object {
        const val KEYSTORE = "AndroidKeyStore"
        const val AES_GCM = "AES/GCM/NoPadding"
        const val NONCE_BYTES = 12
        const val TAG_BITS = 128
        val lock = Any()
    }
}
