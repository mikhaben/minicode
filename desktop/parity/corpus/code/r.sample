Month <- rides$Month
trips <- data.frame(table(Month))
m <- rides %>%
  filter(Distance.km > 0) %>%
  group_by(Month) %>%
  summarise(Total.km = sum(Distance.km), Mean.speed = median(Speed))
t <- merge(m, trips, by = "Month")  # join the trip counts
names(t)[4] <- "trips"
t$trips <- as.integer(t$trips)

ggplot(t, aes(x = Month, y = Total.km, label = t$trips)) +
  geom_col(fill = "steelblue") +
  geom_line(aes(y = Mean.speed * 40, group = 1), colour = "orange", linewidth = 1.2) +
  geom_text(vjust = -0.5) +  # number of trips above each bar
  theme(axis.text.x = element_text(angle = 45, hjust = 1),
        panel.background = element_rect(fill = "white"),
        panel.grid.minor = element_blank()) +
  scale_y_continuous("Distance (km)", sec.axis = sec_axis(~ . / 40, name = "Mean speed"))
