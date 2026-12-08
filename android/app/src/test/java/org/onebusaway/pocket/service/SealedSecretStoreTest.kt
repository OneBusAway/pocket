package org.onebusaway.pocket.service

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.onebusaway.pocket.core.SecretException

/** Sealed text in memory; [refuses] makes saving fail, as a full phone would. */
class MemorySealedValues : SealedValues {
    val saved = mutableMapOf<String, String>()
    var refuses = false

    override fun get(name: String): String? = saved[name]

    override fun put(name: String, sealed: String?): Boolean {
        if (refuses) return false
        if (sealed == null) saved.remove(name) else saved[name] = sealed
        return true
    }
}

/** Seals by reversing the text. [lostKey] is a phone whose key is gone; [broken], a Keystore that fails. */
class ReversingSealer : Sealer {
    var lostKey = false
    var broken = false

    override fun seal(text: String): String {
        check(!broken) { "the secret is $text" }
        return text.reversed()
    }

    override fun open(sealed: String): String? {
        check(!broken) { "the secret is ${sealed.reversed()}" }
        return if (lostKey) null else sealed.reversed()
    }
}

class SealedSecretStoreTest {
    private val values = MemorySealedValues()
    private val sealer = ReversingSealer()
    private val store = SealedSecretStore(values, sealer)

    @Test fun keepsValuesSealed() {
        store.set("feed", "s3cret")
        assertEquals(mapOf("feed" to "terc3s"), values.saved)
        assertEquals("s3cret", store.get("feed"))
        assertNull(store.get("other"))
    }

    @Test fun replacesAndRemoves() {
        store.set("feed", "one")
        store.set("feed", "two")
        assertEquals("two", store.get("feed"))
        store.remove("feed")
        store.remove("feed")
        assertNull(store.get("feed"))
        assertTrue(values.saved.isEmpty())
    }

    @Test fun aValueThatCanNeverBeReadCountsAsNone() {
        store.set("feed", "s3cret")
        sealer.lostKey = true
        assertNull(store.get("feed"))
    }

    @Test fun aFailingKeystoreIsUnavailableAndNeverNamesTheValue() {
        store.set("feed", "s3cret")
        sealer.broken = true
        for (call in listOf<() -> Unit>({ store.get("feed") }, { store.set("feed", "s3cret") })) {
            try {
                call()
                fail("should be unavailable")
            } catch (e: SecretException.Unavailable) {
                assertEquals("IllegalStateException", e.detail)
            }
        }
    }

    @Test fun aValueThatCannotBeSavedIsUnavailable() {
        values.refuses = true
        for (call in listOf({ store.set("feed", "s3cret") }, { store.remove("feed") })) {
            try {
                call()
                fail("should be unavailable")
            } catch (e: SecretException.Unavailable) {
                assertEquals("the value couldn't be saved", e.detail)
            }
        }
    }
}
