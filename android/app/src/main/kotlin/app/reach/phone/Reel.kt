package app.reach.phone

object Reel {
    private const val LEAST = 0.12
    private const val MOST = 0.85

    /** From where to where a finger moves so that the page scrolls by [by], in parts of the screen. */
    fun swipe(at: Double, by: Double): Pair<Double, Double> {
        val d = -by.coerceIn(LEAST - MOST, MOST - LEAST)
        // Starts under the pointer if there is room, else as near to it as possible.
        val from = at.coerceIn(maxOf(LEAST, LEAST - d), minOf(MOST, MOST - d))
        return from to from + d
    }
}
