package net.spectators.mixin;

import net.minecraft.client.gui.components.ChatComponent;
import net.minecraft.client.multiplayer.chat.GuiMessageTag;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.MessageSignature;
import net.spectators.SpectatorsClient;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(ChatComponent.class)
abstract class ChatComponentMixin {
    @Inject(method = "addPlayerMessage", at = @At("RETURN"))
    private void spectators$chat(Component line, MessageSignature signature, GuiMessageTag tag, CallbackInfo ci) {
        SpectatorsClient.chat(line);
    }
}
