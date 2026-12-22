package org.onebusaway.pocket.service

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray

/** A few small values kept between launches: SharedPreferences in the app, memory in tests. */
interface KeyValueStore {
    fun getLong(key: String): Long?

    fun putLong(key: String, value: Long?)

    fun getStringList(key: String): List<String>?

    fun putStringList(key: String, value: List<String>?)
}

/** In memory only: tests, and the demo. */
class MemoryStore : KeyValueStore {
    private val values = mutableMapOf<String, Any>()

    override fun getLong(key: String): Long? = values[key] as? Long

    override fun putLong(key: String, value: Long?) {
        if (value == null) values.remove(key) else values[key] = value
    }

    @Suppress("UNCHECKED_CAST")
    override fun getStringList(key: String): List<String>? = values[key] as? List<String>

    override fun putStringList(key: String, value: List<String>?) {
        if (value == null) values.remove(key) else values[key] = value.toList()
    }
}

/** Backed by the app's SharedPreferences. String lists are kept as JSON arrays, in order. */
class SharedPreferencesStore(context: Context, name: String) : KeyValueStore {
    private val prefs: SharedPreferences = context.getSharedPreferences(name, Context.MODE_PRIVATE)

    override fun getLong(key: String): Long? = if (prefs.contains(key)) prefs.getLong(key, 0) else null

    override fun putLong(key: String, value: Long?) {
        prefs.edit().apply { if (value == null) remove(key) else putLong(key, value) }.apply()
    }

    override fun getStringList(key: String): List<String>? {
        val json = prefs.getString(key, null) ?: return null
        return runCatching {
            val array = JSONArray(json)
            List(array.length()) { array.getString(it) }
        }.getOrNull()
    }

    override fun putStringList(key: String, value: List<String>?) {
        prefs.edit().apply {
            if (value == null) remove(key) else putString(key, JSONArray(value).toString())
        }.apply()
    }
}

/**
 * The stops the rider saved ("My Stops"), in the order they saved them, and
 * the routes they picked at each.
 */
class SavedStops(private val store: KeyValueStore) {
    private val _ids = MutableStateFlow(store.getStringList(KEY).orEmpty())
    val ids: StateFlow<List<String>> = _ids.asStateFlow()

    private val _routes = MutableStateFlow(
        _ids.value.mapNotNull { id -> store.getStringList(routesKey(id))?.let { id to it.toSet() } }.toMap(),
    )

    /** The routes picked at saved stops; a stop with none shows them all. */
    val routes: StateFlow<Map<String, Set<String>>> = _routes.asStateFlow()

    fun contains(id: String): Boolean = id in _ids.value

    /** Saves [id] at the end of the list, showing [picked] there, or unsaves it and forgets its routes. */
    fun toggle(id: String, picked: Set<String> = emptySet()) {
        val now = _ids.value
        val next = if (id in now) now - id else now + id
        _ids.value = next
        store.putStringList(KEY, next)
        putRoutes(id, if (id in next) picked else emptySet())
    }

    /** The routes to show at the saved stop [id]: none means all. */
    fun setRoutes(id: String, picked: Set<String>) {
        if (contains(id)) putRoutes(id, picked)
    }

    private fun putRoutes(id: String, picked: Set<String>) {
        store.putStringList(routesKey(id), picked.takeIf { it.isNotEmpty() }?.sorted())
        _routes.value = if (picked.isEmpty()) _routes.value - id else _routes.value + (id to picked)
    }

    /** Forgets every stop (Change Agency: the old stops mean nothing now). */
    fun removeAll() {
        _ids.value.forEach { putRoutes(it, emptySet()) }
        _ids.value = emptyList()
        store.putStringList(KEY, null)
    }

    companion object {
        const val KEY = "savedStopIDs"

        private fun routesKey(id: String) = "savedStopRoutes:$id"
    }
}
