package org.onebusaway.pocket

import android.content.Context
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.security.KeyStore
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.onebusaway.pocket.service.KeystoreSealer
import org.onebusaway.pocket.service.PreferencesSealedValues
import org.onebusaway.pocket.service.SealedSecretStore

/** The app's key store against the phone's real Keystore, under names only this test uses. */
@RunWith(AndroidJUnit4::class)
class KeystoreSecretStoreTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val prefs = context.getSharedPreferences(NAME, Context.MODE_PRIVATE)

    private fun store() = SealedSecretStore(PreferencesSealedValues(prefs), KeystoreSealer(NAME))

    private fun forgetKey() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.deleteEntry(NAME)

    @After fun cleanUp() {
        forgetKey()
        context.deleteSharedPreferences(NAME)
    }

    @Test fun keepsAValueSealedBetweenLaunches() {
        store().set("feed", "s3cret-ключ")
        // A new store, as after the app restarts.
        assertEquals("s3cret-ключ", store().get("feed"))
        assertFalse(prefs.getString("feed", "")!!.contains("s3cret"))
        store().remove("feed")
        assertNull(store().get("feed"))
        assertFalse(prefs.contains("feed"))
    }

    @Test fun sealsTheSameValueDifferentlyEachTime() {
        val sealer = KeystoreSealer(NAME)
        val first = sealer.seal("s3cret")
        assertNotEquals(first, sealer.seal("s3cret"))
        assertEquals("s3cret", sealer.open(first))
    }

    @Test fun aValueThePhoneCanNoLongerReadCountsAsNone() {
        store().set("feed", "s3cret")
        // Changed on disk: no longer what the phone sealed.
        val sealed = prefs.getString("feed", null)!!
        prefs.edit().putString("feed", sealed.dropLast(4) + "AAAA").commit()
        assertNull(store().get("feed"))
        prefs.edit().putString("feed", "not sealed at all").commit()
        assertNull(store().get("feed"))
        // The phone's key gone, and then a new one made.
        prefs.edit().putString("feed", sealed).commit()
        forgetKey()
        assertNull(store().get("feed"))
        store().set("other", "x")
        assertNull(store().get("feed"))
    }

    private companion object {
        const val NAME = "keystore-secret-store-test"
    }
}
