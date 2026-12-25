package com.francksalem.controlmypc

import android.app.Application
import com.francksalem.controlmypc.net.Hub

class App : Application() {
    lateinit var hub: Hub
    override fun onCreate() {
        super.onCreate()
        hub = Hub(this)
    }
}
